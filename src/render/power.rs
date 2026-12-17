//! What a Power Profile control shows. The frames themselves are drawn by
//! `crate::power::format` (Linux, from the provider's state); this module
//! owns the frame type `crate::ui::Ui` sends, and the frames shown where
//! there are no power profiles at all.

use super::tile::{self, MUTED_TEXT_COLOR, TEXT_COLOR};
use crate::controller::Controller;
use serde_json::{Value, json};

/// One frame for one Power Profile control.
#[derive(Debug, Clone, PartialEq)]
pub enum PowerFrame {
    /// A key: its image, and the native title OpenDeck paints over it (the
    /// profile's name; empty when the text is baked into the image).
    Key { image: String, title: String },
    /// A dial's touch strip: a `setFeedback` payload keyed by the items of
    /// `assets/layouts/power-profile.json`. A partial payload (only the
    /// status line) leaves the other items as they are.
    Strip(Value),
}

/// Off Linux: the action is registered (the manifest is shared) but there
/// is no provider to talk to, so the control says so and does nothing.
pub fn linux_only(controller: Controller) -> PowerFrame {
    match controller {
        Controller::Keypad => {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{card}{title}{state}</svg>"#,
                card = tile::card(),
                title = tile::text_line(40.0, 13.0, false, MUTED_TEXT_COLOR, "Power Profile"),
                state = tile::text_line(66.0, 16.0, true, TEXT_COLOR, "Linux only"),
            );
            PowerFrame::Key {
                image: tile::data_uri(&svg),
                title: String::new(),
            }
        }
        Controller::Encoder => PowerFrame::Strip(json!({
            "name": "Power Profile",
            "status": "Linux only",
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_linux_a_key_and_a_dial_say_linux_only() {
        let PowerFrame::Key { image, title } = linux_only(Controller::Keypad) else {
            panic!("a key gets a key frame");
        };
        assert!(tile::decode(&image).contains(">Linux only<"));
        assert_eq!(title, "");
        let PowerFrame::Strip(strip) = linux_only(Controller::Encoder) else {
            panic!("a dial gets a strip frame");
        };
        assert_eq!(strip["status"], "Linux only");
        super::super::assert_keys_in_layout(
            &strip,
            include_str!("../../assets/layouts/power-profile.json"),
        );
    }
}
