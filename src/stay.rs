//! Где стоит окно и какой щелчок его закрывает. Без Windows, чтобы проверять тестами.

/// Прямоугольник на экране: левый край, верх, ширина, высота.
pub type Area = (i32, i32, i32, i32);

/// Ширина тайника или инвентаря в долях высоты игры: они открываются у левого и правого края.
const SIDE: f32 = 0.616;

pub fn side(game: Area) -> i32 {
    (game.3 as f32 * SIDE) as i32
}

/// Точка там, где игра открывает тайник, инвентарь, торговца, дары ритуала и книгу экспедиции.
pub fn on_side(game: Area, x: i32) -> bool {
    let s = side(game);
    x >= game.0 && x < game.0 + s || x >= game.0 + game.2 - s && x < game.0 + game.2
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

pub fn overlap(a: Area, b: Area) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Закрывает ли окно щелчок по игре. `busy` — игрок проверяет вещи в тайнике или инвентаре:
/// переключить вкладку, взять или переложить вещь не значит закрыть цену.
pub fn closes(busy: bool, game: Area, x: i32) -> bool {
    !(busy && on_side(game, x))
}
