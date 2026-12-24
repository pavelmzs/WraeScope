//! Правка числа в поле «мин» или «макс»: текст, курсор и клавиши.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    /// Цифра, точка или минус.
    Char(char),
    Back,
    Delete,
    Left,
    Right,
    Home,
    End,
    Enter,
}

/// Длиннее чисел у предметов не бывает.
const LONG: usize = 9;

/// Поле, которое сейчас правят. В тексте только цифры, точка и минус, поэтому место курсора — это байт.
#[derive(Clone, PartialEq, Debug)]
pub struct Edit {
    pub row: usize,
    pub max: bool,
    pub text: String,
    pub caret: usize,
    /// Что стояло в поле до правки.
    was: String,
}

impl Edit {
    /// Число остаётся в поле, курсор встаёт в конец.
    pub fn new(row: usize, max: bool, v: Option<f32>) -> Edit {
        let text = v.map_or(String::new(), crate::eval::num);
        Edit { row, max, caret: text.len(), was: text.clone(), text }
    }

    pub fn press(&mut self, k: Key) {
        let signed = self.text.starts_with('-');
        match k {
            // минус меняет знак, где бы ни стоял курсор
            Key::Char('-') if signed => {
                self.text.remove(0);
                self.caret = self.caret.saturating_sub(1);
            }
            Key::Char('-') => {
                self.text.insert(0, '-');
                self.caret += 1;
            }
            Key::Char('.') if self.text.contains('.') => {}
            Key::Char(c) if self.text.len() < LONG => {
                // перед минусом цифре не место
                self.caret = self.caret.max(signed as usize);
                self.text.insert(self.caret, c);
                self.caret += 1;
            }
            Key::Back if self.caret > 0 => {
                self.caret -= 1;
                self.text.remove(self.caret);
            }
            Key::Delete if self.caret < self.text.len() => drop(self.text.remove(self.caret)),
            Key::Left => self.caret = self.caret.saturating_sub(1),
            Key::Right => self.caret = (self.caret + 1).min(self.text.len()),
            Key::Home => self.caret = 0,
            Key::End => self.caret = self.text.len(),
            _ => {}
        }
    }

    /// Новая граница. None — число не тронули или набрано не число, Some(None) — границу стёрли.
    pub fn result(&self) -> Option<Option<f32>> {
        match self.text.as_str() {
            s if s == self.was => None,
            "" | "-" => Some(None),
            s => s.parse().ok().map(Some),
        }
    }

    /// Поставить курсор туда, куда щёлкнули: `x` от начала текста, `width` — ширина его первых букв.
    pub fn point(&mut self, x: f32, mut width: impl FnMut(&str) -> f32) {
        let far = |w: f32| (w - x).abs();
        let all: Vec<f32> = (0..=self.text.len()).map(|n| far(width(&self.text[..n]))).collect();
        self.caret = (0..all.len()).min_by(|a, b| all[*a].total_cmp(&all[*b])).unwrap_or(0);
    }
}
