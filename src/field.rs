//! Le champ d'écriture : un curseur, une sélection, comme partout.

#[derive(Default)]
pub struct Field {
    pub text: String,
    /// positions en octets dans `text` ; la sélection va de `anchor` à `cursor`
    pub cursor: usize,
    pub anchor: usize,
}

impl Field {
    pub fn range(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn selected(&self) -> &str {
        let (a, b) = self.range();
        &self.text[a..b]
    }

    pub fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.anchor = self.cursor;
        self.text = text;
    }

    pub fn clear(&mut self) {
        self.set(String::new());
    }

    /// Écrit à la place de la sélection.
    pub fn insert(&mut self, s: &str) {
        let (a, b) = self.range();
        let room = 8000usize.saturating_sub(self.text.chars().count());
        let s: String = s.chars().filter(|c| !c.is_control() || *c == '\n').take(room).collect();
        self.text.replace_range(a..b, &s);
        self.cursor = a + s.len();
        self.anchor = self.cursor;
    }

    fn before(&self, i: usize) -> usize {
        self.text[..i].chars().next_back().map_or(0, |c| i - c.len_utf8())
    }

    fn after(&self, i: usize) -> usize {
        self.text[i..].chars().next().map_or(i, |c| i + c.len_utf8())
    }

    /// Début du mot d'avant (Ctrl + flèche, Ctrl + Retour arrière).
    fn word_before(&self) -> usize {
        let head = self.text[..self.cursor].trim_end();
        head.rfind(char::is_whitespace).map_or(0, |i| self.after(i))
    }

    fn word_after(&self) -> usize {
        let tail = &self.text[self.cursor..];
        let skip = tail.len() - tail.trim_start().len();
        tail[skip..].find(char::is_whitespace).map_or(self.text.len(), |i| self.cursor + skip + i)
    }

    pub fn move_to(&mut self, i: usize, keep: bool) {
        self.cursor = i.min(self.text.len());
        while !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
        if !keep {
            self.anchor = self.cursor;
        }
    }

    pub fn left(&mut self, keep: bool, word: bool) {
        let (a, b) = self.range();
        let to = if a != b && !keep { a } else if word { self.word_before() } else { self.before(self.cursor) };
        self.move_to(to, keep);
    }

    pub fn right(&mut self, keep: bool, word: bool) {
        let (a, b) = self.range();
        let to = if a != b && !keep { b } else if word { self.word_after() } else { self.after(self.cursor) };
        self.move_to(to, keep);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub fn backspace(&mut self, word: bool) {
        if self.cursor == self.anchor {
            self.anchor = if word { self.word_before() } else { self.before(self.cursor) };
        }
        self.insert("");
    }

    pub fn delete(&mut self, word: bool) {
        if self.cursor == self.anchor {
            self.anchor = if word { self.word_after() } else { self.after(self.cursor) };
        }
        self.insert("");
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn selection_et_remplacement() {
        let mut f = Field::default();
        f.insert("été chaud");
        f.select_all();
        assert_eq!(f.selected(), "été chaud");
        f.insert("hiver");
        assert_eq!(f.text, "hiver");
        f.left(true, false);
        f.left(true, false);
        assert_eq!(f.selected(), "er");
        f.backspace(false);
        assert_eq!((f.text.as_str(), f.cursor), ("hiv", 3));
    }

    #[test]
    fn mots_et_accents() {
        let mut f = Field::default();
        f.insert("un été très chaud");
        f.backspace(true);
        assert_eq!(f.text, "un été très ");
        f.move_to(0, false);
        f.right(false, true);
        f.right(true, true);
        assert_eq!(f.selected(), " été");
        f.move_to(4, false);
        f.delete(false);
        assert_eq!(f.text, "un té très ");
    }
}
