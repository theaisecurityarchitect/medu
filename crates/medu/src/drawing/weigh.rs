//! Finds out what drawing a page of a PDF costs, before it is drawn.
//!
//! A small file can ask for endless work: parts may be used any number of
//! times, and within each other. The reader of PDF files does what it is told,
//! so that the page is gone through here first, with each part looked at only
//! once and counted as often as it is used.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use hayro_interpret::hayro_syntax::content::TypedIter;
use hayro_interpret::hayro_syntax::content::ops::{self as ops, TypedInstruction as Op};
use hayro_interpret::hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Stream,
};
use hayro_interpret::hayro_syntax::page::{Page, Resources};
use hayro_interpret::hayro_syntax::xref::XRef;

use super::pdf::{MAX_PART, MAX_PROGRAM, unpacked};

/// The most a page may cost: as many bytes as are read for it, about as many as
/// it takes in memory, or a tenth of a microsecond each.
const MAX_COST: u64 = 256 << 20;
/// The most letters written at once. All of them are held in memory.
const MAX_LETTERS: usize = 1 << 20;
/// The most letters written at once that other things are cut to, and on a
/// whole page. Their outlines are held in memory.
const MAX_CUTTING: (usize, usize) = (2_000, 50_000);
/// The most pieces one outline may have. All of them are held in memory.
const MAX_PATH: u64 = 1 << 20;
/// The most a colour may cost, and how long the description of dashes may be.
const MAX_COLOR: u64 = 16_000;
const MAX_DASHES: u64 = 1024;
/// How deep parts may be used within each other. The reader stops there too.
const MAX_WITHIN: usize = 48;

const LARGE: &str = "what it draws is too large";
const ITSELF: &str = "a part of it draws itself";
const DEEP: &str = "its parts are nested too deeply";
const SLOW: &str = "its colours take too long to compute";

type Outcome<T> = Result<T, &'static str>;

/// Where a part stands in the file, which tells it from all others.
type Key = (usize, usize);

fn key(dict: &Dict<'_>) -> Key {
    let data = dict.data();
    (data.as_ptr() as usize, data.len())
}

/// Which layers of a document are shown.
pub struct Layers<'a> {
    off: HashSet<ObjectIdentifier>,
    xref: &'a XRef,
}

impl<'a> Layers<'a> {
    pub fn of(xref: &'a XRef) -> Self {
        let mut off = HashSet::new();
        let all = xref
            .get::<Dict<'_>>(xref.root_id())
            .and_then(|root| root.get::<Dict<'_>>("OCProperties"));
        if let Some(all) = all
            && let Some(config) = all.get::<Dict<'_>>("D")
        {
            let ids = |list: Option<Array<'_>>| -> Vec<ObjectIdentifier> {
                list.iter()
                    .flat_map(|l| l.raw_iter())
                    .filter_map(|o| o.as_obj_ref().map(Into::into))
                    .collect()
            };
            if config
                .get::<Name<'_>>("BaseState")
                .is_some_and(|n| *n == *b"OFF")
            {
                off.extend(ids(all.get("OCGs")));
            }
            for id in ids(config.get("ON")) {
                off.remove(&id);
            }
            off.extend(ids(config.get("OFF")));
        }
        Self { off, xref }
    }

    /// Whether an expression over layers hides what belongs to it. The reader
    /// of PDF files knows none of these.
    pub fn hides(&self, properties: &Dict<'_>) -> bool {
        let hidden = |dict: &Dict<'_>| {
            let mut left = 1000;
            dict.get::<Array<'_>>("VE")
                .is_some_and(|e| self.holds(&e, &mut left) == Some(false))
        };
        hidden(properties) || properties.get::<Dict<'_>>("OC").is_some_and(|d| hidden(&d))
    }

    /// Whether something belongs to a layer that is not shown.
    pub fn is_off(&self, dict: &Dict<'_>) -> bool {
        dict.get_ref("OC")
            .is_some_and(|r| self.off.contains(&ObjectIdentifier::from(r)))
    }

    /// Whether an expression is true. `None` if it cannot be read.
    fn holds(&self, e: &Array<'_>, left: &mut usize) -> Option<bool> {
        let mut items = e.raw_iter();
        let MaybeRef::NotRef(Object::Name(word)) = items.next()? else {
            return None;
        };
        let mut found = Vec::new();
        for item in items {
            *left = left.checked_sub(1)?;
            let (object, id) = match item {
                MaybeRef::Ref(r) => {
                    let id = ObjectIdentifier::from(r);
                    (self.xref.get::<Object<'_>>(id), Some(id))
                }
                MaybeRef::NotRef(o) => (Some(o), None),
            };
            found.push(match (object, id) {
                (Some(Object::Array(inner)), _) => {
                    // Each step into another one is taken from the same
                    // number, so that they cannot go in circles.
                    *left = left.checked_sub(20)?;
                    self.holds(&inner, left)?
                }
                (_, Some(id)) => !self.off.contains(&id),
                _ => return None,
            });
        }
        match (&*word, found.as_slice()) {
            (b"And", all) => Some(all.iter().all(|v| *v)),
            (b"Or", all) => Some(all.iter().any(|v| *v)),
            (b"Not", [one]) => Some(!one),
            _ => None,
        }
    }
}

/// The names that a content may use.
struct Names<'a> {
    of: Resources<'a>,
    key: Key,
}

impl<'a> Names<'a> {
    /// Those of a part, if it has some of its own.
    fn own(dict: &Dict<'a>) -> Option<Self> {
        let own = dict.get::<Dict<'a>>("Resources")?;
        Some(Self {
            key: key(&own),
            of: Resources::new(own),
        })
    }

    fn none() -> Self {
        Self {
            key: (0, 0),
            of: Resources::new(Dict::empty()),
        }
    }
}

/// What one letter of a font costs.
enum Letters {
    Outlines,
    /// Letters that are little drawings, by their codes.
    Drawn(Box<[u64; 256]>),
}

/// What a colour space, a function or a gradient costs.
#[derive(Clone, Copy, Default)]
struct Value {
    /// Each time it is read.
    read: u64,
    /// For each colour that is computed with it, beyond what all colours cost.
    each: u64,
    /// Whether a colour is one number, so that a picture has few of them.
    single: bool,
}

/// What matters of the state while a content is gone through.
#[derive(Clone, Default)]
struct State<'a> {
    font: Option<Rc<Dict<'a>>>,
    /// Whether things are cut to the letters.
    cuts: bool,
    /// How long the description of the dashes is.
    dashes: u64,
    /// What a colour of areas and of lines costs.
    areas: u64,
    lines: u64,
}

/// What of a state changes the cost of a part that begins with it.
type Begins = (Key, bool, u64, u64, u64);

impl State<'_> {
    fn begins(&self) -> Begins {
        let font = self.font.as_ref().map_or((0, 0), |f| key(f));
        (font, self.cuts, self.dashes, self.areas, self.lines)
    }

    /// What it costs to paint something.
    fn paints(&self) -> u64 {
        self.areas.saturating_add(self.lines)
    }
}

/// What a page costs that is weighed.
pub struct Weigher<'a, 'l> {
    layers: &'l Layers<'a>,
    contents: HashMap<(Key, Key, Begins), u64>,
    values: HashMap<Key, Value>,
    fonts: HashMap<(Key, Key), Rc<Letters>>,
    /// The parts that are kept once they were read.
    kept: HashSet<Key>,
    within: Vec<Key>,
    /// What was read here, and what is kept.
    spent: u64,
    cutting: usize,
    /// Whether letters are used to cut other things.
    pub cuts: bool,
    /// The most that a colour of a gradient costs.
    pub shades: u64,
}

impl<'a, 'l> Weigher<'a, 'l> {
    /// Looks at all a page draws, and at the looks of its fields if they are
    /// drawn too. Gives an error if that is too much.
    pub fn weigh(page: &Page<'a>, layers: &'l Layers<'a>, looks: &[&Stream<'a>]) -> Outcome<Self> {
        let mut all = Self {
            layers,
            contents: HashMap::new(),
            values: HashMap::new(),
            fonts: HashMap::new(),
            kept: HashSet::new(),
            within: Vec::new(),
            spent: 0,
            cutting: 0,
            cuts: false,
            shades: 0,
        };
        let mut size = 0_u64;
        let mut add = |part: Stream<'_>| {
            // The same part may be named many times.
            size += unpacked(&part, MAX_PART).ok_or(LARGE)?.bytes as u64 + 1;
            (size <= MAX_PART as u64).then_some(()).ok_or(LARGE)
        };
        match page.raw().get::<Object<'a>>("Contents") {
            Some(Object::Stream(one)) => add(one)?,
            Some(Object::Array(parts)) => parts.iter::<Stream<'_>>().try_for_each(add)?,
            _ => {}
        }
        all.spend(size)?;
        let names = Names {
            of: page.resources().clone(),
            key: (1, 1),
        };
        let cost = all.content(page.typed_operations(), &names, &State::default())?;
        all.spend(cost)?;
        for look in looks {
            let cost = all.drawing(look, &names, &State::default())?;
            all.spend(cost)?;
        }
        Ok(all)
    }

    fn spend(&mut self, cost: u64) -> Outcome<()> {
        self.spent = self.spent.saturating_add(cost);
        (self.spent <= MAX_COST).then_some(()).ok_or(LARGE)
    }

    /// Measures a part that is no picture.
    fn part(&mut self, stream: &Stream<'a>) -> Outcome<u64> {
        let size = unpacked(stream, MAX_PART).ok_or(LARGE)?.bytes as u64;
        self.spend(size)?;
        Ok(size)
    }

    /// What a drawing costs each time it is used.
    fn drawing(
        &mut self,
        stream: &Stream<'a>,
        outer: &Names<'a>,
        state: &State<'a>,
    ) -> Outcome<u64> {
        let dict = stream.dict();
        if self.layers.hides(dict) {
            return Err("it has a hidden layer that cannot be kept apart");
        }
        let own = Names::own(dict);
        let names = own.as_ref().unwrap_or(outer);
        let here = key(dict);
        let all = (here, names.key, state.begins());
        if let Some(cost) = self.contents.get(&all) {
            return Ok(*cost);
        }
        if self.within.contains(&here) {
            return Err(ITSELF);
        }
        if self.within.len() >= MAX_WITHIN {
            return Err(DEEP);
        }
        let size = self.part(stream)?;
        let data = stream.decoded_data().unwrap_or_default();
        self.within.push(here);
        let inner = self.content(TypedIter::new(&data), names, state)?;
        self.within.pop();
        let cost = inner.saturating_add(size).saturating_add(256);
        self.contents.insert(all, cost);
        Ok(cost)
    }

    /// What a function, a colour space or a gradient costs.
    fn value(&mut self, object: &Object<'a>) -> Outcome<Value> {
        let (here, data) = match object {
            Object::Dict(dict) => (key(dict), dict.data()),
            Object::Stream(stream) => (key(stream.dict()), stream.dict().data()),
            Object::Array(list) => {
                let data = list.data();
                ((data.as_ptr() as usize, data.len()), data)
            }
            _ => {
                return Ok(Value {
                    read: 16,
                    ..Value::default()
                });
            }
        };
        if let Some(cost) = self.values.get(&here) {
            return Ok(*cost);
        }
        if self.within.contains(&here) {
            return Err(ITSELF);
        }
        if self.within.len() >= 2 * MAX_WITHIN {
            return Err(DEEP);
        }
        self.spend(data.len() as u64)?;
        let mut cost = Value {
            read: 64 + data.len() as u64,
            ..Value::default()
        };
        self.within.push(here);
        let dict = match object {
            Object::Array(list) => {
                // What a colour profile says is read once.
                let mut items = list.iter::<Object<'a>>();
                let kind = items.next().and_then(Object::into_name);
                let is = |name: &[u8]| kind.as_ref().is_some_and(|k| **k == *name);
                if is(b"ICCBased") {
                    if let Some(profile) = items.next() {
                        self.once(&profile)?;
                    }
                } else {
                    for item in list.iter::<Object<'a>>() {
                        let inner = self.value(&item)?;
                        cost.read = cost.read.saturating_add(inner.read);
                        cost.each = cost.each.saturating_add(inner.each);
                    }
                    cost.single = is(b"Indexed") || is(b"I") || is(b"Separation");
                    cost.each += u64::from(is(b"DeviceN"));
                }
                None
            }
            Object::Stream(stream) => {
                let size = self.part(stream)?;
                let (read, each) = data_cost(stream, size)?;
                cost.read = cost.read.saturating_add(read);
                cost.each = cost.each.saturating_add(each);
                Some(stream.dict())
            }
            Object::Dict(dict) => Some(dict),
            _ => None,
        };
        if let Some(dict) = dict {
            for name in [
                "Function",
                "Functions",
                "ColorSpace",
                "Alternate",
                "Shading",
            ] {
                if let Some(inner) = dict.get::<Object<'a>>(name) {
                    let inner = self.value(&inner)?;
                    cost.read = cost.read.saturating_add(inner.read);
                    cost.each = cost.each.saturating_add(inner.each);
                }
            }
            if dict.contains_key("ShadingType") {
                self.shades = self.shades.max(cost.each);
            }
        }
        if cost.each > MAX_COLOR {
            return Err(SLOW);
        }
        self.within.pop();
        self.values.insert(here, cost);
        Ok(cost)
    }

    /// Looks at something that is kept once it was read.
    fn once(&mut self, object: &Object<'a>) -> Outcome<Value> {
        let here = match object {
            Object::Dict(dict) => key(dict),
            Object::Stream(stream) => key(stream.dict()),
            Object::Array(list) => (list.data().as_ptr() as usize, list.data().len()),
            _ => return Ok(Value::default()),
        };
        let cost = self.value(object)?;
        if self.kept.insert(here) {
            self.spend(cost.read)?;
        }
        Ok(cost)
    }

    /// The parts of a font, which are read once.
    fn font(&mut self, dict: &Dict<'a>, outer: &Names<'a>) -> Outcome<Rc<Letters>> {
        let here = (key(dict), outer.key);
        if let Some(known) = self.fonts.get(&here) {
            return Ok(known.clone());
        }
        if self.within.contains(&here.0) {
            return Err(ITSELF);
        }
        self.within.push(here.0);
        let inner = dict
            .get::<Array<'a>>("DescendantFonts")
            .and_then(|d| d.iter::<Dict<'a>>().next());
        for dict in [Some(dict), inner.as_ref()].into_iter().flatten() {
            let described = dict.get::<Dict<'a>>("FontDescriptor");
            let parts =
                ["ToUnicode", "Encoding", "CIDToGIDMap"].map(|name| dict.get::<Stream<'a>>(name));
            let files = ["FontFile", "FontFile2", "FontFile3"]
                .map(|name| described.as_ref()?.get::<Stream<'a>>(name));
            for part in parts.into_iter().chain(files).flatten() {
                if self.kept.insert(key(part.dict())) {
                    self.part(&part)?;
                }
                // One table of letters may go on from another.
                if let Some(more) = part.dict().get::<Stream<'a>>("UseCMap") {
                    self.part(&more)?;
                }
            }
        }
        let mut letters = Letters::Outlines;
        if let Some(drawn) = dict.get::<Dict<'a>>("CharProcs") {
            let own = Names::own(dict);
            let names = own.as_ref().unwrap_or(outer);
            let mut costs = HashMap::new();
            let mut most = 0;
            for name in drawn.keys() {
                if let Some(glyph) = drawn.get::<Stream<'a>>(&name) {
                    // It keeps the dashes of what is around it.
                    let state = State {
                        dashes: MAX_DASHES,
                        ..State::default()
                    };
                    let cost = self.drawing(&glyph, names, &state)?;
                    most = most.max(cost);
                    costs.insert(name.to_vec(), cost);
                }
            }
            // A code that is not named here may be any of them.
            let mut all = Box::new([most; 256]);
            let named = dict
                .get::<Dict<'a>>("Encoding")
                .and_then(|e| e.get::<Array<'a>>("Differences"));
            let mut code = 0_usize;
            for item in named.iter().flat_map(|n| n.iter::<Object<'a>>()) {
                match item {
                    Object::Number(n) => code = n.as_i64().clamp(0, 256) as usize,
                    Object::Name(name) => {
                        if let Some(cost) = all.get_mut(code) {
                            *cost = costs.get(&*name).copied().unwrap_or(0);
                        }
                        code = (code + 1).min(256);
                    }
                    _ => {}
                }
            }
            letters = Letters::Drawn(all);
        }
        self.within.pop();
        let letters = Rc::new(letters);
        self.fonts.insert(here, letters.clone());
        Ok(letters)
    }

    /// What writing some letters at once costs.
    fn text<'s>(
        &mut self,
        state: &State<'a>,
        names: &Names<'a>,
        parts: impl Iterator<Item = &'s [u8]>,
    ) -> Outcome<u64> {
        // Letters that are drawn may use the names of where they are written.
        let font = match &state.font {
            Some(font) => Some(self.font(font, names)?),
            None => None,
        };
        let (mut cost, mut n) = (state.paints(), 0);
        for part in parts {
            n += part.len();
            if n > MAX_LETTERS {
                return Err("it writes too many letters at once");
            }
            cost = cost.saturating_add(16 * part.len() as u64);
            if let Some(Letters::Drawn(costs)) = font.as_deref() {
                // Each thing they draw may have the colour of the text.
                let more = 1 + state.paints() / 16;
                for b in part {
                    let one = costs[usize::from(*b)].saturating_mul(more);
                    cost = cost.saturating_add(one);
                }
            }
        }
        if state.cuts {
            self.cutting += n;
            if n > MAX_CUTTING.0 || self.cutting > MAX_CUTTING.1 {
                return Err("it cuts too much to the shape of letters");
            }
        }
        Ok(cost)
    }

    /// What a dictionary of settings costs.
    fn settings(
        &mut self,
        dict: &Dict<'a>,
        names: &Names<'a>,
        state: &mut State<'a>,
    ) -> Outcome<u64> {
        let mut cost = dict.data().len() as u64;
        for name in ["TR", "TR2"] {
            if let Some(curve) = dict.get::<Object<'a>>(name) {
                cost = cost.saturating_add(self.curve(&curve)?);
            }
        }
        if let Some(mask) = dict.get::<Dict<'a>>("SMask") {
            if let Some(curve) = mask.get::<Object<'a>>("TR") {
                cost = cost.saturating_add(self.curve(&curve)?);
            }
            if let Some(group) = mask.get::<Stream<'a>>("G") {
                let space = group.dict().get::<Dict<'a>>("Group");
                if let Some(space) = space.and_then(|g| g.get::<Object<'a>>("CS")) {
                    cost = cost.saturating_add(self.value(&space)?.read);
                }
                cost = cost.saturating_add(self.drawing(&group, names, &State::default())?);
            }
        }
        if let Some(font) = dict.get::<Array<'a>>("Font")
            && let Some(font) = font.iter::<Dict<'a>>().next()
        {
            self.font(&font, names)?;
            state.font = Some(Rc::new(font));
        }
        if let Some(dashes) = dict.get::<Array<'a>>("D") {
            state.dashes = dashes_cost(&dashes)?;
        }
        Ok(cost)
    }

    /// What a curve costs that changes colours. It is computed for all values
    /// that a byte can have.
    fn curve(&mut self, curve: &Object<'a>) -> Outcome<u64> {
        let cost = self.value(curve)?;
        Ok(cost.read.saturating_add(cost.each.saturating_mul(256)))
    }

    /// What a pattern costs.
    fn pattern(&mut self, pattern: Option<Object<'a>>) -> Outcome<u64> {
        match pattern {
            // A tile does not know the names of what is around it.
            Some(Object::Stream(tile)) => self.drawing(&tile, &Names::none(), &State::default()),
            Some(Object::Dict(dict)) => {
                let shading = dict.get::<Object<'a>>("Shading");
                Ok(self.gradient(shading)? + dict.data().len() as u64)
            }
            _ => Ok(0),
        }
    }

    /// What it costs to paint with a gradient, of which some colours are
    /// computed each time.
    fn gradient(&mut self, shading: Option<Object<'a>>) -> Outcome<u64> {
        Ok(match shading {
            Some(shading) => 64 + self.once(&shading)?.each * 256,
            None => 0,
        })
    }

    /// What the colours of a picture cost.
    fn colors(dict: &Dict<'_>, space: Value) -> u64 {
        let colors = if space.single { 256 } else { pixels(dict) };
        space.each.saturating_mul(colors)
    }

    fn object(
        &mut self,
        object: &Stream<'a>,
        names: &Names<'a>,
        state: &State<'a>,
    ) -> Outcome<u64> {
        let dict = object.dict();
        let kind = dict.get::<Name<'a>>("Subtype");
        if kind.is_some_and(|k| *k == *b"Form") {
            return self.drawing(object, names, state);
        }
        // The picture itself is measured when it is drawn.
        if self.layers.hides(dict) {
            return Err("it has a hidden layer that cannot be kept apart");
        }
        let space = dict.get::<Object<'a>>("ColorSpace");
        let space = space.or_else(|| dict.get::<Object<'a>>("CS"));
        let cost = dict.data().len() as u64;
        let space = match space {
            Some(Object::Name(name)) => self.named_space(&name, names)?,
            Some(space) => self.once(&space)?,
            None => Value::default(),
        };
        // They are computed once.
        if self.kept.insert(key(dict)) {
            self.spend(Self::colors(dict, space))?;
        }
        Ok(cost)
    }

    /// What a colour of a space costs that has a name.
    fn named_space(&mut self, name: &Name<'_>, names: &Names<'a>) -> Outcome<Value> {
        match names.of.get_color_space(name) {
            Some(space) => self.once(&space),
            None => Ok(Value::default()),
        }
    }

    /// What the instructions of a content cost.
    fn content(
        &mut self,
        mut all_ops: TypedIter<'_>,
        names: &Names<'a>,
        begin: &State<'a>,
    ) -> Outcome<u64> {
        let mut all = 0_u64;
        let mut path = 0_u64;
        let mut state = begin.clone();
        let (mut saved, mut deepest) = (Vec::new(), 0);
        while let Some(op) = all_ops.next() {
            let cost = match op {
                Op::SaveState(_) => {
                    saved.push(state.clone());
                    // Each state that is kept takes memory.
                    let mut cost = 16 + state.dashes;
                    if saved.len() > deepest {
                        deepest = saved.len();
                        cost += 1024;
                    }
                    if state.cuts {
                        cost += 1 << 16;
                    }
                    cost
                }
                Op::RestoreState(_) => {
                    state = saved.pop().unwrap_or(state);
                    0
                }
                Op::DashPattern(p) => {
                    state.dashes = dashes_cost(p.0)?;
                    0
                }
                Op::MoveTo(_) | Op::LineTo(_) | Op::ClosePath(_) => {
                    path += 1;
                    0
                }
                Op::CubicTo(_) | Op::CubicStartTo(_) | Op::CubicEndTo(_) => {
                    path += 1;
                    0
                }
                Op::RectPath(_) => {
                    path += 5;
                    0
                }
                Op::EndPath(_) => {
                    path = 0;
                    0
                }
                Op::FillPathNonZero(_)
                | Op::FillPathNonZeroCompatibility(_)
                | Op::FillPathEvenOdd(_) => {
                    path = 0;
                    state.areas
                }
                Op::StrokePath(_)
                | Op::CloseAndStrokePath(_)
                | Op::FillAndStrokeNonZero(_)
                | Op::FillAndStrokeEvenOdd(_)
                | Op::CloseFillAndStrokeNonZero(_)
                | Op::CloseFillAndStrokeEvenOdd(_) => {
                    path = 0;
                    state.dashes.saturating_add(state.paints())
                }
                Op::SetGraphicsState(gs) => match names.of.get_ext_g_state(gs.0) {
                    Some(dict) => self.settings(&dict, names, &mut state)?,
                    None => 0,
                },
                Op::ColorSpaceStroke(ops::ColorSpaceStroke(name)) => {
                    state.lines = self.named_space(name, names)?.each;
                    state.lines
                }
                Op::ColorSpaceNonStroke(ops::ColorSpaceNonStroke(name)) => {
                    state.areas = self.named_space(name, names)?.each;
                    state.areas
                }
                Op::StrokeColorDeviceGray(_)
                | Op::StrokeColorDeviceRgb(_)
                | Op::StrokeColorCmyk(_) => {
                    state.lines = 0;
                    0
                }
                Op::NonStrokeColorDeviceGray(_)
                | Op::NonStrokeColorDeviceRgb(_)
                | Op::NonStrokeColorCmyk(_) => {
                    state.areas = 0;
                    0
                }
                Op::StrokeColor(_) => state.lines,
                Op::NonStrokeColor(_) => state.areas,
                Op::StrokeColorNamed(c) => {
                    let pattern = c.1.and_then(|name| names.of.get_pattern(name));
                    state.lines.saturating_add(self.pattern(pattern)?)
                }
                Op::NonStrokeColorNamed(c) => {
                    let pattern = c.1.and_then(|name| names.of.get_pattern(name));
                    state.areas.saturating_add(self.pattern(pattern)?)
                }
                Op::Shading(s) => {
                    let shading = names.of.get_shading(s.0);
                    self.gradient(shading)?
                }
                Op::XObject(x) => match names.of.get_x_object(x.0) {
                    Some(object) => {
                        // A part begins without an outline.
                        path = 0;
                        self.object(&object, names, &state)?
                            .saturating_add(state.areas)
                    }
                    None => 0,
                },
                Op::InlineImage(image) => {
                    let dict = image.0.dict();
                    let space = dict.get::<Name<'_>>("CS");
                    let space = space.or_else(|| dict.get::<Name<'_>>("ColorSpace"));
                    let space = match space {
                        Some(name) => self.named_space(&name, names)?,
                        None => Value::default(),
                    };
                    Self::colors(dict, space).saturating_add(state.areas)
                }
                Op::TextFont(font) => {
                    state.font = names.of.get_font(font.0).map(Rc::new);
                    if let Some(font) = &state.font {
                        self.font(font, names)?;
                    }
                    0
                }
                Op::TextRenderingMode(mode) => {
                    state.cuts = matches!(mode.0.as_i64(), 4..=7);
                    self.cuts |= state.cuts;
                    0
                }
                Op::ShowText(t) => self.text(&state, names, std::iter::once(t.0.as_bytes()))?,
                Op::NextLineAndShowText(t) => {
                    self.text(&state, names, std::iter::once(t.0.as_bytes()))?
                }
                Op::ShowTextWithParameters(t) => {
                    self.text(&state, names, std::iter::once(t.2.as_bytes()))?
                }
                Op::ShowTexts(t) => {
                    let texts: Vec<_> =
                        t.0.iter::<Object<'_>>()
                            .filter_map(Object::into_string)
                            .collect();
                    self.text(&state, names, texts.iter().map(|t| t.as_bytes()))?
                }
                _ => 0,
            };
            if path > MAX_PATH {
                return Err("it has an outline with too many pieces");
            }
            all = all.saturating_add(cost);
            if all > MAX_COST {
                return Err(LARGE);
            }
        }
        Ok(all)
    }
}

/// What the description of dashes costs each time a line is drawn with it.
fn dashes_cost(dashes: &Array<'_>) -> Outcome<u64> {
    let long = dashes.data().len() as u64;
    (long <= MAX_DASHES)
        .then_some(long)
        .ok_or("it has a line with too many dashes")
}

/// How many pixels a picture says to have.
fn pixels(dict: &Dict<'_>) -> u64 {
    let side = |long: &str, short: &str| {
        let get = |key| dict.get::<u32>(key).unwrap_or(0);
        u64::from(get(long).max(get(short)))
    };
    side("Width", "W").saturating_mul(side("Height", "H"))
}

/// What the data of a function or a gradient costs, `size` bytes: to read it,
/// and for each colour that is computed with it.
fn data_cost(stream: &Stream<'_>, size: u64) -> Outcome<(u64, u64)> {
    let dict = stream.dict();
    let number = |name: &str| dict.get::<u32>(name).map_or(0, u64::from);
    let count = |name: &str| {
        dict.get::<Array<'_>>(name)
            .map_or(0, |a| a.raw_iter().count() as u64)
    };
    let bits = size.saturating_mul(8);
    match dict.get::<u32>("FunctionType") {
        // Values that take some bits in the file take 32 here.
        Some(0) => {
            let samples = bits / number("BitsPerSample").max(1);
            let (inputs, outputs) = (count("Size"), count("Range") / 2);
            // All corners around a place are mixed.
            if inputs > 24 {
                return Err(SLOW);
            }
            let each = (1 << inputs) * (inputs + outputs) / 100;
            return Ok((samples.saturating_mul(4), each));
        }
        // Programs run once for each colour.
        Some(4) => {
            return if size > MAX_PROGRAM as u64 {
                Err(LARGE)
            } else {
                Ok((size.saturating_mul(32), size / 300))
            };
        }
        _ => {}
    }
    let shading = dict.get::<u32>("ShadingType").unwrap_or(0);
    if !(4..=7).contains(&shading) {
        return Ok((size, 0));
    }
    // Corners and patches take a few bits in the file and much more here.
    let colors = if dict.contains_key("Function") {
        1
    } else {
        (count("Decode") / 2).saturating_sub(2)
    };
    let (place, color) = (2 * number("BitsPerCoordinate"), number("BitsPerComponent"));
    let (bits_each, bytes_each) = match shading {
        4 | 5 => {
            let one = place + colors * color;
            (one.div_ceil(8) * 8, 400 + 48 * colors)
        }
        // Each has at least the places and colours that it does not share.
        6 => (8 * place + 2 * color * colors, 1000 + 48 * colors),
        _ => (12 * place + 2 * color * colors, 1000 + 48 * colors),
    };
    let pieces = bits / bits_each.max(1);
    Ok((size.saturating_add(pieces.saturating_mul(bytes_each)), 0))
}
