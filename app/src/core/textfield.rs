//! A one-line text field's contents and caret, edited from WM_CHAR / WM_KEYDOWN.
//! Drawing is the caller's; this only keeps the text right.

#[derive(Default, Clone, Debug)]
pub struct TextField {
    pub text: String,
    /// Caret position, in chars.
    pub caret: usize,
    pub max_chars: usize,
}

/// What a key did.
#[derive(Debug, PartialEq)]
pub enum Edit {
    Changed,
    Submit,
    Paste,
    None,
}

impl TextField {
    pub fn new(max_chars: usize) -> Self {
        Self { text: String::new(), caret: 0, max_chars }
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(i, _)| i)
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.chars().take(self.max_chars).collect();
        self.caret = self.len();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
    }

    /// Text typed or pasted at the caret; line breaks become spaces.
    pub fn insert(&mut self, s: &str) {
        let room = self.max_chars.saturating_sub(self.len());
        let s: String = s.chars().map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).take(room).collect();
        let at = self.byte_at(self.caret);
        self.text.insert_str(at, &s);
        self.caret += s.chars().count();
    }

    /// A WM_CHAR. Control characters edit; anything else is typed.
    pub fn char(&mut self, c: u32) -> Edit {
        match c {
            0x08 => {
                if self.caret > 0 {
                    let (a, b) = (self.byte_at(self.caret - 1), self.byte_at(self.caret));
                    self.text.replace_range(a..b, "");
                    self.caret -= 1;
                    return Edit::Changed;
                }
                Edit::None
            }
            0x0D => Edit::Submit,
            0x16 => Edit::Paste,
            // Ctrl+Backspace: the word before the caret.
            0x7F => {
                let before: Vec<char> = self.text.chars().take(self.caret).collect();
                let mut i = before.len();
                while i > 0 && before[i - 1] == ' ' {
                    i -= 1;
                }
                while i > 0 && before[i - 1] != ' ' {
                    i -= 1;
                }
                let (a, b) = (self.byte_at(i), self.byte_at(self.caret));
                self.text.replace_range(a..b, "");
                self.caret = i;
                Edit::Changed
            }
            c if c < 0x20 => Edit::None,
            c => match char::from_u32(c) {
                Some(ch) => {
                    self.insert(&ch.to_string());
                    Edit::Changed
                }
                None => Edit::None,
            },
        }
    }

    /// A WM_KEYDOWN for keys WM_CHAR does not bring: arrows, Home/End, Delete.
    pub fn key(&mut self, vk: u32) -> Edit {
        match vk {
            0x25 => self.caret = self.caret.saturating_sub(1),
            0x27 => self.caret = (self.caret + 1).min(self.len()),
            0x24 => self.caret = 0,
            0x23 => self.caret = self.len(),
            0x2E => {
                if self.caret < self.len() {
                    let (a, b) = (self.byte_at(self.caret), self.byte_at(self.caret + 1));
                    self.text.replace_range(a..b, "");
                    return Edit::Changed;
                }
                return Edit::None;
            }
            _ => return Edit::None,
        }
        Edit::Changed
    }

    /// The text before the caret (to measure where to draw it).
    pub fn before_caret(&self) -> &str {
        &self.text[..self.byte_at(self.caret)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_editing_and_limits() {
        let mut f = TextField::new(10);
        for c in "héllo".chars() {
            f.char(c as u32);
        }
        assert_eq!(f.text, "héllo");
        f.key(0x25);
        f.key(0x25);
        f.char(0x08);
        assert_eq!(f.text, "hélo");
        assert_eq!(f.before_caret(), "hé");
        f.key(0x2E);
        assert_eq!(f.text, "héo");
        f.key(0x23);
        f.insert("a\nb c d e f g");
        assert_eq!(f.text.chars().count(), 10, "capped");
        assert!(!f.text.contains('\n'));
        f.char(0x7F);
        assert_eq!(f.char(0x0D), Edit::Submit);
        assert_eq!(f.char(0x16), Edit::Paste);
        f.set("abc");
        assert_eq!(f.caret, 3);
    }
}
