//! Где стоит окно относительно игры и экрана. Без Windows, чтобы проверять тестами.

/// Прямоугольник на экране: левый край, верх, ширина, высота.
pub type Area = (i32, i32, i32, i32);

/// Ширина тайника или инвентаря в долях высоты игры: они открываются у левого и правого края.
const SIDE: f32 = 0.616;

pub fn side(game: Area) -> i32 {
    (game.3 as f32 * SIDE) as i32
}

/// Место окна относительно игры. Считается от одного края: окно бывает узким и широким,
/// и при смене ширины этот край стоит на месте.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub right: bool,
    /// От края игры до того же края окна.
    pub x: i32,
    pub y: i32,
}

impl Place {
    /// Обычное место: рядом с тайником или инвентарём, не закрывая их.
    pub fn usual(game: Area, cursor_x: i32) -> Place {
        Place { right: cursor_x > game.0 + game.2 / 2, x: side(game), y: game.3 / 18 }
    }

    /// Куда окно перетащили. Держится за тот край игры, к которому оно ближе.
    pub fn moved(game: Area, (x, y): (i32, i32), w: i32) -> Place {
        let (left, right) = (x - game.0, game.0 + game.2 - x - w);
        let r = right < left;
        Place { right: r, x: if r { right } else { left }, y: y - game.1 }
    }

    pub fn at(&self, game: Area, w: i32) -> (i32, i32) {
        (if self.right { game.0 + game.2 - self.x - w } else { game.0 + self.x }, game.1 + self.y)
    }

    pub fn save(&self) -> String {
        format!("{} {} {}\n", if self.right { "right" } else { "left" }, self.x, self.y)
    }

    pub fn load(s: &str) -> Option<Place> {
        let mut p = s.split_whitespace();
        let right = match p.next()? {
            "right" => true,
            "left" => false,
            _ => return None,
        };
        let mut n = || p.next()?.parse::<i32>().ok().filter(|v| v.abs() < 100_000);
        Some(Place { right, x: n()?, y: n()? })
    }
}

/// Задвинуть окно на экран целиком, а если оно больше экрана, показать верхний левый угол.
pub fn fit((x, y): (i32, i32), (w, h): (i32, i32), screen: Area) -> (i32, i32) {
    let put = |v: i32, size: i32, from: i32, room: i32| v.min(from + room - size).max(from);
    (put(x, w, screen.0, screen.2), put(y, h, screen.1, screen.3))
}

/// Позиция всплывающего меню по якорю `anchor`, размеру **видимой карточки** `size`,
/// рабочей области `work` (`rcWork` без панели задач), отступу `margin` и выбранной стороне раскрытия.
pub fn popup_fit(anchor: (i32, i32), (w, h): (i32, i32), work: Area, margin: i32, grow_up: bool, grow_left: bool) -> (i32, i32) {
    let x = if grow_left { anchor.0 - w } else { anchor.0 };
    let y = if grow_up { anchor.1 - h } else { anchor.1 };
    let inner = (work.0 + margin, work.1 + margin, (work.2 - 2 * margin).max(0), (work.3 - 2 * margin).max(0));
    fit((x, y), (w, h), inner)
}

pub fn overlap(a: Area, b: Area) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_fit_corners_and_sides() {
        let work = (0, 0, 1920, 1040); // панель задач снизу 40px
        assert_eq!(popup_fit((1850, 1030), (264, 260), work, 6, true, true), (1586, 770));
        assert_eq!(popup_fit((20, 20), (264, 260), work, 6, false, false), (20, 20));
        assert_eq!(popup_fit((1910, 10), (264, 260), work, 6, false, true), (1646, 10));
        assert_eq!(popup_fit((10, 1035), (264, 260), work, 6, true, false), (10, 774));
    }

    #[test]
    fn popup_fit_taskbar_and_overflow_clamping() {
        // панель задач сверху (y=40)
        assert_eq!(popup_fit((1800, 42), (264, 260), (0, 40, 1920, 1040), 6, false, true), (1536, 46));
        // панель задач слева (x=60)
        assert_eq!(popup_fit((62, 500), (264, 260), (60, 0, 1860, 1080), 6, false, false), (66, 500));
        // переполнение ^ ближе к нижнему краю: при росте меню вверх нижний край остаётся на месте
        let p1 = popup_fit((1700, 960), (264, 260), (0, 0, 1920, 1040), 6, true, true);
        let p2 = popup_fit((1700, 960), (264, 382), (0, 0, 1920, 1040), 6, true, true);
        assert_eq!(p1.1 + 260, p2.1 + 382);
        // отрицательный X второго монитора
        assert_eq!(popup_fit((-200, 1030), (264, 260), (-1920, 0, 1920, 1040), 6, true, true), (-464, 770));
        // меню выше рабочей области: прижимается к верхнему левому углу без паники
        assert_eq!(popup_fit((100, 100), (400, 900), (0, 0, 300, 400), 6, true, true), (6, 6));
    }
}
