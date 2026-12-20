//! What colours for print look like on a screen.
//!
//! Four numbers for inks say nothing about a colour until it is known which
//! press and paper they are for. A colour profile tells; a document may name
//! one, and otherwise one for common coated paper is used.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use crate::profile::Reader;

/// The profile used where the document names none.
static USUAL: &[u8] = include_bytes!("../profiles/CGATS001Compat-v2-micro.icc");

thread_local! {
    /// The profile of the document this thread works on.
    static OWN: RefCell<Option<Rc<Reader>>> = const { RefCell::new(None) };
}

/// Holds for as long as it lives that colours look as a profile says.
pub struct Press(Option<Rc<Reader>>);

impl Press {
    /// Reads the profile of a document.
    pub fn set(data: &[u8]) -> Result<Self, &'static str> {
        let own = Rc::new(Reader::new(data, 4)?);
        Ok(Self(OWN.replace(Some(own))))
    }
}

impl Drop for Press {
    fn drop(&mut self) {
        OWN.set(self.0.take());
    }
}

/// A colour of four inks in sRGB, everything from 0 to 1.
pub fn to_rgb(inks: [f32; 4]) -> [f32; 3] {
    // The numbers are those that are written into a PDF.
    let inks = inks.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let own = OWN.with_borrow(Clone::clone);
    let seen = match &own {
        Some(own) => own.to_srgb(&inks).ok(),
        None => {
            static READER: OnceLock<Option<Reader>> = OnceLock::new();
            let usual = READER.get_or_init(|| Reader::new(USUAL, 4).ok());
            usual.as_ref().and_then(|r| r.to_srgb(&inks).ok())
        }
    };
    match seen.as_deref() {
        Some([r, g, b]) => [*r, *g, *b].map(|v| f32::from(v) / 255.0),
        _ => {
            let [c, m, y, k] = inks.map(|v| 1.0 - f32::from(v) / 255.0);
            [c * k, m * k, y * k]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inks_look_like_print() {
        let near = |inks: [f32; 4], want: [u8; 3]| {
            let got = to_rgb(inks).map(|v| (v * 255.0).round() as u8);
            let far = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max();
            assert!(far <= Some(12), "{inks:?} is {got:?}, not {want:?}");
        };
        // Paper, and what the inks of SWOP look like.
        near([0.0; 4], [255, 255, 255]);
        near([1.0, 0.0, 0.0, 0.0], [0, 174, 239]);
        near([0.0, 1.0, 0.0, 0.0], [236, 0, 140]);
        near([0.0, 0.0, 1.0, 0.0], [255, 242, 0]);
        near([0.0, 0.0, 0.0, 1.0], [35, 31, 32]);
    }

    #[test]
    fn a_profile_holds_only_while_it_is_set() {
        assert!(Press::set(b"nothing").is_err());
        let before = to_rgb([0.2, 0.4, 0.6, 0.1]);
        {
            let _press = Press::set(USUAL).expect("a profile");
            assert_eq!(to_rgb([0.2, 0.4, 0.6, 0.1]), before);
            assert!(OWN.with_borrow(Option::is_some));
        }
        assert!(OWN.with_borrow(Option::is_none));
    }
}
