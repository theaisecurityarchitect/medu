//! The structure of a tagged PDF: which text is a heading, a list item or a
//! table cell, in reading order, for those who do not see the page.

use std::collections::HashMap;
use std::num::{NonZeroU16, NonZeroU32};

use krilla::surface::Surface;
use krilla::tagging::{
    Artifact, ArtifactType, ContentTag, Identifier, ListNumbering, Node, SpanTag, TableHeaderScope,
    Tag as KTag, TagGroup, TagKind, TagTree,
};

use crate::frame::{ArtifactKind, Role, Tag};
use crate::model::Heads;

/// Where in the structure something is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    node: usize,
    /// Set within things that are no part of the text, such as a page header.
    artifact: Option<ArtifactKind>,
    /// The figure around it, to which everything drawn belongs.
    figure: Option<usize>,
}

enum Child {
    Element(usize),
    Content(Identifier),
}

struct Element {
    role: Role,
    children: Vec<Child>,
}

#[derive(PartialEq)]
struct Open {
    place: Place,
    lang: Option<String>,
}

/// Collects the structure while pages are drawn.
pub struct Structure {
    elements: Vec<Element>,
    /// Elements by parent and number: one that goes on over a page break is
    /// found again.
    known: HashMap<(usize, u64), usize>,
    open: Option<Open>,
    /// Links in headers and the like, by page and number.
    header_links: HashMap<(usize, u64), usize>,
    page: usize,
    /// The text of links, which describes them to those who cannot see.
    link_texts: HashMap<usize, String>,
    /// Numbers for elements made here, counted down so that they do not meet
    /// those of the layout.
    own: u64,
    /// The language of the document.
    lang: String,
    /// Whether what is drawn is a part of something else, such as a pattern,
    /// and has no structure of its own.
    pub bare: bool,
}

/// The outermost element.
const ROOT: usize = 0;

impl Structure {
    /// An empty structure.
    pub fn new(lang: &str) -> Self {
        Self {
            elements: vec![Element {
                role: Role::Part,
                children: Vec::new(),
            }],
            known: HashMap::new(),
            open: None,
            header_links: HashMap::new(),
            page: 0,
            link_texts: HashMap::new(),
            own: u64::MAX,
            lang: lang.to_owned(),
            bare: false,
        }
    }

    /// The place outside of all elements.
    pub fn root() -> Place {
        Place {
            node: ROOT,
            artifact: None,
            figure: None,
        }
    }

    fn child(&mut self, parent: usize, id: u64, role: &Role) -> usize {
        if let Some(at) = self.known.get(&(parent, id)) {
            return *at;
        }
        let at = self.elements.len();
        self.elements.push(Element {
            role: role.clone(),
            children: Vec::new(),
        });
        self.elements[parent].children.push(Child::Element(at));
        self.known.insert((parent, id), at);
        at
    }

    /// The place within the elements that `tags` name, outermost first.
    pub fn enter(&mut self, mut place: Place, tags: &[Tag]) -> Place {
        for tag in tags {
            if self.bare || place.artifact.is_some() {
                break;
            }
            match tag.role {
                Role::Artifact(kind) => place.artifact = Some(kind),
                _ => {
                    place.node = self.child(place.node, tag.id, &tag.role);
                    if matches!(tag.role, Role::Figure(_) | Role::Formula(_)) {
                        place.figure = Some(place.node);
                    }
                }
            }
        }
        place
    }

    /// The place of a piece of text, which may be part of a link.
    fn text_place(&mut self, mut place: Place, link: Option<u64>) -> Place {
        if place.artifact.is_some() {
            return place;
        }
        if place.node == ROOT {
            // Text outside of any paragraph is one of its own.
            self.own -= 1;
            place.node = self.child(ROOT, self.own, &Role::Paragraph);
        }
        if let Some(id) = link {
            place.node = self.child(place.node, id, &Role::Link);
        }
        place
    }

    fn start(&mut self, surface: &mut Surface, open: Open, tag: ContentTag) {
        if self.open.as_ref() == Some(&open) {
            return;
        }
        self.finish(surface);
        let id = surface.start_tagged(tag);
        if open.place.artifact.is_none() {
            self.elements[open.place.node]
                .children
                .push(Child::Content(id));
        }
        self.open = Some(open);
    }

    /// Says that a piece of text follows.
    pub fn text(
        &mut self,
        surface: &mut Surface,
        place: Place,
        link: Option<u64>,
        lang: &str,
        text: &str,
    ) {
        if self.bare {
            return;
        }
        let place = self.text_place(place, link);
        // The text of a link in a header is no part of the document, but it
        // tells where the link leads.
        let node = match (link, place.artifact) {
            (None, _) | (_, Some(ArtifactKind::Decoration)) => None,
            (Some(_), None) => Some(place.node),
            (Some(id), Some(_)) => Some(self.header_link(id)),
        };
        if let Some(node) = node {
            let known = self.link_texts.entry(node).or_default();
            if known.len() < 500 {
                known.extend(text.chars().take(500));
            }
        }
        if place.artifact.is_some() {
            return self.artifact(surface, place);
        }
        let other = (lang != self.lang).then(|| lang.to_owned());
        let open = Open {
            place,
            lang: other.clone(),
        };
        self.start(
            surface,
            open,
            ContentTag::Span(SpanTag::empty().with_lang(other.as_deref())),
        );
    }

    /// Says that lines, areas or a picture follow. They are decoration unless
    /// they stand in a figure.
    pub fn drawing(&mut self, surface: &mut Surface, place: Place) {
        if self.bare {
            return;
        }
        if place.artifact.is_none()
            && let Some(node) = place.figure
        {
            let place = Place {
                node,
                ..Self::root()
            };
            self.start(surface, Open { place, lang: None }, ContentTag::Other);
        } else {
            self.artifact(surface, place);
        }
    }

    fn artifact(&mut self, surface: &mut Surface, place: Place) {
        let kind = place.artifact.unwrap_or(ArtifactKind::Decoration);
        let place = Place {
            node: ROOT,
            artifact: Some(kind),
            figure: None,
        };
        let kind = match kind {
            ArtifactKind::Header => ArtifactType::Header,
            ArtifactKind::Footer => ArtifactType::Footer,
            ArtifactKind::Page => ArtifactType::PaginationOther,
            ArtifactKind::Decoration => ArtifactType::Layout,
        };
        self.start(
            surface,
            Open { place, lang: None },
            ContentTag::Artifact(Artifact::with_kind(kind)),
        );
    }

    /// Ends what was said to follow. Needed before the state of the surface
    /// is changed and at the end of a page.
    pub fn finish(&mut self, surface: &mut Surface) {
        if !self.bare && self.open.take().is_some() {
            surface.end_tagged();
        }
    }

    /// Says that a new page begins.
    pub fn next_page(&mut self) {
        self.page += 1;
    }

    /// The element of a link in a header: one for each page.
    fn header_link(&mut self, id: u64) -> usize {
        let key = (self.page, id);
        if let Some(node) = self.header_links.get(&key) {
            return *node;
        }
        let node = self.text_place(Self::root(), Some(id)).node;
        self.header_links.insert(key, node);
        node
    }

    /// The first heading that leaves out a level: its text, its level, and
    /// the level before it.
    pub fn skipped_level(&self) -> Option<(&str, u8, u8)> {
        let mut before = 0;
        for element in &self.elements {
            if let Role::Heading(level, text) = &element.role {
                if *level > before + 1 {
                    return Some((text, *level, before));
                }
                before = *level;
            }
        }
        None
    }

    /// The element of a link, and what describes it.
    pub fn link(&mut self, place: Place, id: u64) -> usize {
        let place = match place.artifact {
            // The dots of a table of contents belong to its link.
            None | Some(ArtifactKind::Decoration) => Place {
                artifact: None,
                ..place
            },
            // A link in a header can be followed and has to be announced.
            Some(_) => return self.header_link(id),
        };
        self.text_place(place, Some(id)).node
    }

    /// The element of a field to be filled in, also of one in a header.
    pub fn field(&mut self, place: Place) -> usize {
        let place = match place.artifact {
            None => self.text_place(place, None),
            Some(_) => self.text_place(Self::root(), None),
        };
        self.own -= 1;
        self.child(place.node, self.own, &Role::Field)
    }

    /// The text of a link.
    pub fn link_text(&self, node: usize) -> Option<&str> {
        self.link_texts
            .get(&node)
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
    }

    /// Adds the area of a link that can be clicked.
    pub fn add(&mut self, node: usize, id: Identifier) {
        self.elements[node].children.push(Child::Content(id));
    }

    /// The finished tree.
    pub fn into_tree(self) -> TagTree {
        // Children stand behind their parents in the list, so the groups can
        // be put together from the end without going down into the depth.
        let mut groups: Vec<Option<TagGroup>> = self.elements.iter().map(|_| None).collect();
        let mut tree = TagTree::new().with_lang(Some(self.lang));
        for (at, element) in self.elements.into_iter().enumerate().rev() {
            let children: Vec<Node> = element
                .children
                .into_iter()
                .filter_map(|c| match c {
                    Child::Content(id) => Some(Node::Leaf(id)),
                    Child::Element(e) => groups[e].take().map(Node::Group),
                })
                .collect();
            if at == ROOT {
                tree.children = children;
                break;
            }
            // Cells without content keep the rows of a table even; anything
            // else that is empty says nothing.
            if !children.is_empty() || matches!(element.role, Role::Cell { .. }) {
                groups[at] = Some(TagGroup::with_children(kind(element.role), children));
            }
        }
        tree
    }
}

fn kind(role: Role) -> TagKind {
    match role {
        Role::Part | Role::Panel(_) | Role::Area(_) | Role::Ornament { .. } | Role::Artifact(_) => {
            KTag::Div.into()
        }
        Role::Paragraph => KTag::P.into(),
        Role::Title => KTag::Title.into(),
        Role::Code => KTag::Code.into(),
        Role::Heading(level, title) => KTag::Hn(
            NonZeroU16::new(u16::from(level)).unwrap_or(NonZeroU16::MIN),
            Some(title.to_string()),
        )
        .into(),
        Role::List { numbered, .. } => KTag::L(if numbered {
            ListNumbering::Decimal
        } else {
            ListNumbering::Disc
        })
        .into(),
        Role::Item => KTag::LI.into(),
        Role::Label => KTag::Lbl.into(),
        Role::Body => KTag::LBody.into(),
        Role::Table { .. } => KTag::Table.into(),
        Role::Head => KTag::THead.into(),
        Role::Rows => KTag::TBody.into(),
        Role::Foot => KTag::TFoot.into(),
        Role::Row => KTag::TR.into(),
        Role::Cell {
            heads,
            columns,
            rows,
            ..
        } => {
            let span = |n: u32| NonZeroU32::new(n).filter(|n| n.get() > 1);
            let scope = match heads {
                Heads::None => None,
                Heads::Column => Some(TableHeaderScope::Column),
                Heads::Row => Some(TableHeaderScope::Row),
                Heads::Both => Some(TableHeaderScope::Both),
            };
            if let Some(scope) = scope {
                KTag::TH(scope)
                    .with_col_span(span(columns))
                    .with_row_span(span(rows))
                    .into()
            } else {
                KTag::TD
                    .with_col_span(span(columns))
                    .with_row_span(span(rows))
                    .into()
            }
        }
        Role::Figure(alt) => KTag::Figure(alt.map(|a| a.to_string())).into(),
        Role::Formula(alt) => KTag::Formula(Some(alt.to_string())).into(),
        Role::Caption => KTag::Caption.into(),
        Role::Quote => KTag::BlockQuote.into(),
        Role::Contents => KTag::TOC.into(),
        Role::Entry(_) => KTag::TOCI.into(),
        Role::Note => KTag::Note.into(),
        Role::Link => KTag::Link.into(),
        Role::Field => KTag::Form.into(),
    }
}
