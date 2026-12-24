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
    All,
    Copy,
    Cut,
    Paste,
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
    /// Другой край выделения; без выделения там же, где курсор.
    anchor: usize,
    /// Что стояло в поле до правки.
    was: String,
}

impl Edit {
    /// Число остаётся в поле, курсор встаёт в конец.
    pub fn new(row: usize, max: bool, v: Option<f32>) -> Edit {
        let text = v.map_or(String::new(), crate::eval::num);
        Edit { row, max, caret: text.len(), anchor: text.len(), was: text.clone(), text }
    }

    /// Выделенный кусок; пустой, если ничего не выделено.
    pub fn picked(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    /// Поставить курсор; `extend` — тянуть за ним выделение.
    fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.len());
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Убрать кусок текста, курсор встаёт на его место.
    fn cut(&mut self, r: std::ops::Range<usize>) {
        self.go(r.start, false);
        self.text.replace_range(r, "");
    }

    /// `extend` — нажато вместе с Shift.
    pub fn press(&mut self, k: Key, extend: bool) {
        let sel = self.picked();
        let some = !sel.is_empty();
        match k {
            Key::Char(c) => self.put(c),
            Key::Back | Key::Delete if some => self.cut(sel),
            Key::Back if self.caret > 0 => self.cut(self.caret - 1..self.caret),
            Key::Delete if self.caret < self.text.len() => self.cut(self.caret..self.caret + 1),
            // стрелка без Shift снимает выделение и встаёт у его края
            Key::Left if some && !extend => self.go(sel.start, false),
            Key::Right if some && !extend => self.go(sel.end, false),
            Key::Left => self.go(self.caret.saturating_sub(1), extend),
            Key::Right => self.go(self.caret + 1, extend),
            Key::Home => self.go(0, extend),
            Key::End => self.go(self.text.len(), extend),
            Key::All => self.all(),
            _ => {}
        }
    }

    /// Набранное встаёт на место выделенного.
    fn put(&mut self, c: char) {
        let sel = self.picked();
        let some = !sel.is_empty();
        let rest = [&self.text[..sel.start], &self.text[sel.end..]].concat();
        if c == '.' && rest.contains('.') || c != '-' && rest.len() >= LONG {
            return;
        }
        if some {
            self.cut(sel);
        }
        let signed = self.text.starts_with('-');
        match c {
            // минус меняет знак, где бы ни стоял курсор
            '-' if signed => {
                if !some {
                    self.text.remove(0);
                    self.go(self.caret.saturating_sub(1), false);
                }
            }
            '-' => {
                self.text.insert(0, '-');
                self.go(self.caret + 1, false);
            }
            _ => {
                // перед минусом цифре не место
                let at = self.caret.max(signed as usize);
                self.text.insert(at, c);
                self.go(at + 1, false);
            }
        }
    }

    /// Вставить из буфера. Не число — не вставляем ничего.
    pub fn paste(&mut self, s: &str) {
        let s = s.trim().replace(',', ".");
        if s.len() <= LONG && s.chars().all(|c| c.is_ascii_digit() || "-.".contains(c)) && s.parse::<f32>().is_ok() {
            // минус из буфера ставит знак, а не меняет его: «-5» остаётся отрицательным
            let bare = s.trim_start_matches('-');
            bare.chars().for_each(|c| self.put(c));
            if bare.len() < s.len() && !self.text.starts_with('-') {
                self.put('-');
            }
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
    pub fn point(&mut self, x: f32, extend: bool, mut width: impl FnMut(&str) -> f32) {
        let far = |w: f32| (w - x).abs();
        let all: Vec<f32> = (0..=self.text.len()).map(|n| far(width(&self.text[..n]))).collect();
        self.go((0..all.len()).min_by(|a, b| all[*a].total_cmp(&all[*b])).unwrap_or(0), extend);
    }
}
