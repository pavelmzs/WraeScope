//! Страница назначения клавиш. Черновик живёт отдельно от обновлений меню.
use super::*;

pub(super) const WIDTH: f32 = 534.0;
pub(super) const HEIGHT: f32 = 526.0;
const INK: Color = Color(0x142022, 1.0);

#[derive(Default)]
pub(super) struct Editor {
    draft: Bindings,
    defaults: Bindings,
    pub recording: Option<usize>,
    error: Option<String>,
}

impl Editor {
    pub fn new(draft: Bindings) -> Self {
        Self {
            draft,
            ..Default::default()
        }
    }
}

pub(super) fn keyboard(c: &Canvas, x: f32, y: f32, k: f32, ink: Color) {
    c.stroke(
        Rect::new(x - 12. * k, y - 8. * k, 24. * k, 16. * k),
        3. * k,
        1.4 * k,
        ink,
    );
    for dy in [-4., 0.] {
        for dx in [-8., -4., 0., 4., 8.] {
            c.dot(x + dx * k, y + dy * k, k, ink);
        }
    }
    c.line((x - 5. * k, y + 4. * k), (x + 5. * k, y + 4. * k), 1.5 * k, ink);
}

impl MenuInner {
    pub(super) fn record_key(&mut self, vk: u32, ctrl: bool, alt: bool, shift: bool) -> MenuCmd {
        let Some(index) = self.editor.recording else {
            return MenuCmd::None;
        };
        self.editor.error = None;
        if vk == VK_ESCAPE.0 as u32 {
            self.editor.recording = None;
        } else if matches!(vk, 16..=18) {
            return MenuCmd::None;
        } else if let Some(name) = super::super::hotkeys::key_name(vk, ctrl, alt, shift) {
            self.editor.draft.keys[index] = name;
            self.editor.recording = None;
            self.focus = Some(ItemId::Bind(index));
        } else {
            self.editor.error = Some("Используйте A–Z, 0–9 или F1–F24 с Ctrl, Alt или Shift".into());
        }
        MenuCmd::Redraw
    }

    pub(super) fn key_action(&mut self, id: ItemId) -> MenuCmd {
        let edit = &mut self.editor;
        let prev = edit.recording.take();
        edit.error = None;
        match id {
            ItemId::Bind(i) => edit.recording = (prev != Some(i)).then_some(i),
            ItemId::OnlyGame => edit.draft.only_game = !edit.draft.only_game,
            ItemId::Middle | ItemId::ScanMouse => edit.draft.middle = !edit.draft.middle,
            ItemId::ResetKey(i) => edit.draft.keys[i].clone_from(&edit.defaults.keys[i]),
            ItemId::ResetOnlyGame => edit.draft.only_game = edit.defaults.only_game,
            ItemId::ResetMiddle => edit.draft.middle = edit.defaults.middle,
            ItemId::DefaultKeys => edit.draft = Bindings::default(),
            ItemId::SaveKeys => {
                if let Err(msg) = edit.draft.check_available() {
                    edit.error = Some(msg);
                } else if edit.draft.save().is_err() {
                    edit.error = Some("Не удалось сохранить настройки. Проверьте доступ к файлам INI".into());
                } else {
                    let keys = edit.draft.clone();
                    self.push_event(MenuEvent::KeysChanged(keys));
                    return MenuCmd::Close {
                        reason: CloseReason::Esc,
                    };
                }
            }
            _ => return MenuCmd::None,
        }
        MenuCmd::Redraw
    }

    pub(super) fn draw_keys(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let left = x + 20.;
        let right = x + WIDTH - 20.;
        let w = right - left;
        let active = self.active_id();
        let edit = &self.editor;
        let conflict = edit.draft.conflict();
        let mut hit = |rect, id, enabled| {
            self.hits.push(Hit {
                rect,
                id,
                enabled,
                scrollable: false,
                content_y: 0.,
            });
        };
        let reset = |c: &mut Canvas, cy: f32, id: ItemId, custom: bool| {
            let r = Rect::new(right - 33., cy - 13., 26., 26.);
            let hot = active == Some(id);
            let bg = if hot { CARD_HOT } else { Color(0x171A20, 1.) };
            c.fill(r, 6., bg);
            if hot {
                c.stroke(r, 6., 1., GOLD);
            }
            draw_refresh_icon(
                c,
                right - 20.,
                cy,
                if hot {
                    GOLD
                } else if custom {
                    RUNE
                } else {
                    DIM
                },
                bg,
            );
            r
        };
        let title = Font { size: 18., bold: true };
        c.fill(Rect::new(left, y + 18., 42., 42.), 10., Color(0x203536, 1.));
        keyboard(c, left + 21., y + 39., 1., RUNE);
        c.text(
            "Горячие клавиши",
            title,
            Rect::new(left + 56., y + 14., 330., 26.),
            Align::Left,
            false,
            TEXT,
        );
        c.text(
            "Выберите действие и нажмите новое сочетание",
            F_SMALL,
            Rect::new(left + 56., y + 40., 340., 20.),
            Align::Left,
            false,
            DIM,
        );
        let close = Rect::new(right - 30., y + 16., 30., 30.);
        hit(close, ItemId::DismissKeys, true);
        if active == Some(ItemId::DismissKeys) {
            c.fill(close, 6., CARD_HOT);
        }
        c.text("×", Font { size: 19., bold: false }, close, Align::Center, false, TEXT);

        for (top, label, accent) in [(76., "ОСНОВНЫЕ", GOLD), (205., "БОЛЬШАЯ ЭКСПЕДИЦИЯ", RUNE)]
        {
            c.text(
                label,
                F_BADGE,
                Rect::new(left, y + top, 230., 18.),
                Align::Left,
                false,
                accent,
            );
            let start = left + if top < 100. { 84. } else { 160. };
            c.fill(Rect::new(start, y + top + 9., right - start, 1.), 0., LINE);
        }
        let positions = [99., 228., 268., 308., 348.];
        for (i, name) in LABELS.iter().enumerate() {
            let id = ItemId::Bind(i);
            let rect = Rect::new(left, y + positions[i], w, if i == 0 { 52. } else { 37. });
            let recording = edit.recording == Some(i);
            let bad = conflict.as_ref().is_some_and(|(j, _)| *j == i);
            let changed = edit.draft.keys[i] != self.snap.bindings.keys[i];
            let accent = if recording {
                GOLD
            } else if bad {
                BAD
            } else if changed {
                RUNE
            } else {
                TEXT
            };
            hit(Rect { w: w - 38., ..rect }, id, true);
            c.fill(
                rect,
                7.,
                if recording {
                    Color(0x332C21, 1.)
                } else if active == Some(id) {
                    CARD_HOT
                } else {
                    CARD
                },
            );
            if recording || bad {
                c.stroke(rect, 7., 1., accent);
            }
            if changed {
                c.dot(left + 6., rect.y + rect.h / 2., 2., RUNE);
            }
            c.text(
                name,
                F_ROW,
                Rect::new(
                    left + 14.,
                    rect.y + if i == 0 { 4. } else { 0. },
                    252.,
                    if i == 0 { 23. } else { rect.h },
                ),
                Align::Left,
                false,
                TEXT,
            );
            if i == 0 {
                c.text(
                    "Предмет, книга экспедиции или ритуал",
                    F_SMALL,
                    Rect::new(left + 14., rect.y + 25., 265., 20.),
                    Align::Left,
                    false,
                    DIM,
                );
            }
            let cy = rect.y + rect.h / 2.;
            let reset_id = ItemId::ResetKey(i);
            hit(
                reset(c, cy, reset_id, edit.draft.keys[i] != edit.defaults.keys[i]),
                reset_id,
                true,
            );
            if recording {
                c.text(
                    "Нажмите клавиши…",
                    F_BADGE,
                    Rect::new(right - 205., rect.y, 157., rect.h),
                    Align::Right,
                    false,
                    GOLD,
                );
            } else {
                let mut edge = right - 43.;
                for (n, part) in edit.draft.keys[i].rsplit('+').enumerate() {
                    if n > 0 {
                        edge -= 14.;
                        c.text(
                            "+",
                            F_SMALL,
                            Rect::new(edge, cy - 10., 14., 20.),
                            Align::Center,
                            false,
                            DIM,
                        );
                    }
                    let width = (c.measure(part, F_BADGE, 120., false).0 + 14.).clamp(26., 46.);
                    edge -= width;
                    let cap = Rect::new(edge, cy - 11., width, 22.);
                    c.fill(cap, 5., Color(0x13171E, 1.));
                    c.stroke(
                        cap,
                        5.,
                        1.,
                        if active == Some(id) || changed {
                            RUNE
                        } else {
                            Color(0x414958, 1.)
                        },
                    );
                    c.text(part, F_BADGE, cap, Align::Center, false, accent);
                }
                if i == 2 {
                    let badge = Rect::new(edge - 84., cy - 11., 55., 22.);
                    let on = edit.draft.middle;
                    let hot = active == Some(ItemId::ScanMouse);
                    let ink = if hot {
                        GOLD
                    } else if on {
                        RUNE
                    } else {
                        DIM
                    };
                    c.fill(badge, 5., if on { INK } else { BG });
                    c.stroke(badge, 5., 1., if on || hot { ink } else { LINE });
                    c.stroke(Rect::new(badge.x + 7., cy - 7., 10., 14.), 5., 1.2, ink);
                    c.fill(Rect::new(badge.x + 11., cy - 5., 2., 5.), 1., ink);
                    c.text(
                        "СКМ",
                        F_BADGE,
                        Rect::new(badge.x + 19., badge.y, 32., badge.h),
                        Align::Center,
                        false,
                        ink,
                    );
                    if !on {
                        c.line((badge.x + 4., cy + 7.), (badge.x + 51., cy - 7.), 1.4, DIM);
                    }
                    c.text(
                        "или",
                        F_SMALL,
                        Rect::new(edge - 29., cy - 11., 29., 22.),
                        Align::Center,
                        false,
                        DIM,
                    );
                    hit(badge, ItemId::ScanMouse, true);
                }
            }
        }
        for (id, top, label, enabled) in [
            (
                ItemId::OnlyGame,
                155.,
                "Горячие клавиши только в игре",
                edit.draft.only_game,
            ),
            (
                ItemId::Middle,
                389.,
                "Сканировать по нажатию колёсика",
                edit.draft.middle,
            ),
        ] {
            let r = Rect::new(left, y + top, w, 34.);
            hit(Rect { w: w - 38., ..r }, id, true);
            if active == Some(id) {
                c.fill(r, 6., CARD_HOT);
            }
            c.text(
                label,
                F_ROW,
                Rect::new(left + 14., r.y, w - 86., r.h),
                Align::Left,
                false,
                if enabled { TEXT } else { DIM },
            );
            let (reset_id, standard) = if id == ItemId::Middle {
                (ItemId::ResetMiddle, edit.defaults.middle)
            } else {
                (ItemId::ResetOnlyGame, edit.defaults.only_game)
            };
            hit(reset(c, r.y + 17., reset_id, enabled != standard), reset_id, true);
            c.fill(
                Rect::new(right - 77., r.y + 8., 34., 18.),
                9.,
                if enabled { RUNE } else { LINE },
            );
            c.dot(
                right - if enabled { 52. } else { 68. },
                r.y + 17.,
                6.,
                if enabled { INK } else { TEXT },
            );
        }
        let error = edit
            .error
            .as_deref()
            .or_else(|| conflict.as_ref().map(|(_, s)| s.as_str()));
        let hint = match active {
            Some(ItemId::ResetKey(i)) => Some(format!(
                "Вернуть исходное сочетание для «{}» — {}",
                LABELS[i], edit.defaults.keys[i]
            )),
            Some(ItemId::ResetOnlyGame) => Some("Вернуть работу горячих клавиш только в игре".to_owned()),
            Some(ItemId::ResetMiddle) => Some("Вернуть сканирование по нажатию колёсика мыши".to_owned()),
            Some(ItemId::ScanMouse) => {
                Some("СКМ — нажатие колёсика мыши. Щёлкните, чтобы включить или отключить".to_owned())
            }
            _ => None,
        };
        let (msg, ink) = if let Some(hint) = hint.as_deref() {
            (hint, RUNE)
        } else if let Some(err) = error {
            (err, BAD)
        } else if edit.recording.is_some() {
            ("Esc отменяет ввод. Поддерживаются Ctrl, Alt и Shift", GOLD)
        } else {
            (
                "Сканирование реликтов доступно только в игре при открытой коллекции",
                DIM,
            )
        };
        c.text(msg, F_SMALL, Rect::new(left, y + 425., w, 28.), Align::Left, true, ink);
        c.fill(Rect::new(left, y + 461., w, 1.), 0., LINE);
        for (id, label, x0, width) in [
            (ItemId::DefaultKeys, "По умолчанию", left, 123.),
            (ItemId::Back, "Отмена", right - 210., 88.),
            (ItemId::SaveKeys, "Сохранить", right - 112., 112.),
        ] {
            let enabled = id != ItemId::SaveKeys || (conflict.is_none() && edit.recording.is_none());
            let r = Rect::new(x0, y + 476., width, 32.);
            let hot = active == Some(id);
            let primary = id == ItemId::SaveKeys && enabled;
            c.fill(
                r,
                7.,
                if primary {
                    if hot {
                        Color(0xB0E1D7, 1.)
                    } else {
                        RUNE
                    }
                } else if hot {
                    CARD_HOT
                } else {
                    CARD
                },
            );
            if !primary {
                c.stroke(r, 7., 1., if hot { RUNE } else { LINE });
            }
            c.text(
                label,
                F_TITLE,
                r,
                Align::Center,
                false,
                if primary {
                    INK
                } else if enabled {
                    TEXT
                } else {
                    FAINT
                },
            );
            hit(r, id, enabled);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_layout_and_input() {
        let mut menu = MenuInner::new(HWND::default());
        menu.is_open = true;
        menu.work = (-1920, 0, 1920, 1040);
        menu.dpi = 144.;
        let (canvas, _, _) = menu.layout_and_draw(Canvas::new(144.).unwrap());
        menu.activate(ItemId::OpenKeys, false);
        assert_eq!(menu.view, MenuView::Keys);
        let (canvas, pos, size) = menu.layout_and_draw(canvas);
        assert!(pos.0 >= -1920 && pos.0 + size.0 <= 0 && pos.1 >= 0 && pos.1 + size.1 <= 1040);
        assert_eq!(menu.hits.len(), 19);
        for h in &menu.hits {
            let r = h.rect;
            assert_eq!(menu.hit_at(r.x + r.w / 2., r.y + r.h / 2.), Some((h.id, true)));
        }
        menu.activate(ItemId::Bind(2), false);
        menu.record_key(82, false, true, false);
        assert_eq!(menu.editor.draft.keys[2], "Alt+R");
        assert_eq!(menu.snap.bindings.keys[2], "F7");
        menu.activate(ItemId::Bind(1), false);
        menu.record_key(27, false, false, false);
        assert_eq!(menu.editor.draft.keys[1], "Alt+X");
        menu.activate(ItemId::Middle, false);
        assert!(!menu.editor.draft.middle);
        menu.activate(ItemId::ResetKey(2), false);
        assert_eq!(menu.editor.draft.keys[2], "F7");
        assert!(!menu.editor.draft.middle);
        menu.activate(ItemId::OnlyGame, false);
        menu.activate(ItemId::ResetMiddle, false);
        assert!(menu.editor.draft.middle);
        assert!(!menu.editor.draft.only_game);
        menu.activate(ItemId::ResetOnlyGame, false);
        assert_eq!(menu.editor.draft, Bindings::default());
        menu.activate(ItemId::ScanMouse, false);
        assert!(!menu.editor.draft.middle);
        menu.activate(ItemId::DefaultKeys, false);
        assert_eq!(menu.editor.draft, Bindings::default());
        menu.activate(ItemId::Bind(0), false);
        menu.record_key(88, false, true, false);
        let (_canvas, _, _) = menu.layout_and_draw(canvas);
        assert!(menu.hits.iter().any(|h| h.id == ItemId::SaveKeys && !h.enabled));
        menu.activate(ItemId::Back, false);
        assert_eq!(menu.view, MenuView::Main);
        assert_eq!(menu.snap.bindings.keys[0], "Alt+E");
    }
}
