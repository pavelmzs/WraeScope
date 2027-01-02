//! Оценка цепочки Большой экспедиции v1. X хранится в сотых, H — в десятых.
use super::{Mine, MineKind, SlotKind, SlotRune};
use crate::exped_db::ExpedDb;
use std::collections::HashMap;

const K: u64 = 1700;

// Идентификаторы из RuneDef.code. Ни язык, ни порядок записей в EXPD не важны.
macro_rules! rune_table {
    ($($name:ident => $code:ident ($w:literal, $d:literal),)*) => {
        #[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
        pub enum Rune { $($name,)* }

        impl Rune {
            fn from_code(code: &str) -> Option<Self> {
                match code {
                    $(stringify!($code) => Some(Self::$name),)*
                    _ => None,
                }
            }

            fn weights(self) -> (u64, u64) {
                match self { $(Self::$name => ($w, $d),)* }
            }
        }

        #[cfg(test)]
        const CODES: [&str; 33] = [$(stringify!($code),)*];
    };
}

// Порядок строк спецификации v1 используется только в тестовых векторах.
rune_table! {
    Opulent        => RemnantRuneOpulent        (24, 3),
    Power          => RemnantRareRunePower      (0, 0),
    Bond           => RemnantRareRuneBond       (18, 7),
    Death          => RemnantRareRuneDeath      (16, 7),
    Time           => RemnantRareRuneTime       (12, 5),
    Oath           => RemnantRareRuneOath       (10, 8),
    Rebirth        => RemnantRuneRebirth        (8, 4),
    Soul           => RemnantRareRuneSoul       (6, 6),
    Ward           => RemnantRareRuneWard       (4, 7),
    Life           => RemnantRareRuneLife       (4, 6),
    Sky            => RemnantRareRuneSky        (4, 6),
    Earth          => RemnantRareRuneEarth      (4, 5),
    Bloodletting   => RemnantRuneBloodletting   (1, 10),
    Tempest        => RemnantRuneTempest        (1, 9),
    Vision         => RemnantRuneVision         (1, 9),
    Adaptive       => RemnantRuneAdaptive       (1, 8),
    Prismatic      => RemnantRunePrismatic      (1, 9),
    Toxic          => RemnantRuneToxic          (1, 9),
    Celestial      => RemnantRuneCelestial      (1, 9),
    Protective     => RemnantRuneProtective     (1, 8),
    Cyclonic       => RemnantRuneCyclonic       (1, 8),
    Electrocuting  => RemnantRuneElectrocuting  (1, 8),
    Volcanic       => RemnantRuneGasp           (1, 7),
    Arcane         => RemnantRuneArcane         (1, 6),
    Stone          => RemnantRuneStone          (1, 6),
    Rage           => RemnantRuneEnrage         (1, 5),
    Moon           => RemnantRuneMoon           (1, 5),
    Tidal          => RemnantRuneTidal          (1, 5),
    Momentum       => RemnantRuneMomentum       (1, 4),
    Cold           => RemnantRuneCold           (1, 3),
    Fire           => RemnantRuneFire           (1, 3),
    Lightning      => RemnantRuneLightning      (1, 3),
    Wisdom         => RemnantRuneWisdom         (0, 0),
}
use Rune::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DupeReason {
    Inherited,
    Local,
    RepeatCrown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WastedDupe {
    pub i: usize,
    pub slot: usize,
    pub code: Rune,
    pub first_i: usize,
    pub first_slot: usize,
    pub reason: DupeReason,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub x100: u64,
    pub loot_score: u16,
    pub tier: &'static str,
    pub danger_score: u16,
    pub wasted_dupes: Vec<WastedDupe>,
    pub incomplete: bool,
    pub has_waves: bool,
}

pub struct Relic {
    // None внутри рецепта занимает позицию, но не даёт свойства.
    slots: Vec<(Option<Rune>, bool)>,
    incomplete: bool,
}

impl Relic {
    pub fn from_slots(db: &ExpedDb, slots: &[SlotRune]) -> Self {
        let mut incomplete = !(2..=10).contains(&slots.len())
            || slots
                .iter()
                .any(|s| s.has_crown && s.kind == SlotKind::Empty);
        let mut recipe = Vec::new();
        if slots.len() <= 10 && slots.iter().filter(|s| s.kind != SlotKind::Empty).count() >= 2 {
            let end = slots
                .iter()
                .rposition(|s| s.kind != SlotKind::Empty)
                .unwrap()
                + 1;
            for s in &slots[..end] {
                let rune = match s.kind {
                    SlotKind::Known(h) => db.get_by_hash(h).and_then(|r| Rune::from_code(&r.code)),
                    _ => None,
                };
                incomplete |= rune.is_none();
                recipe.push((rune, s.has_crown));
            }
        } else {
            incomplete = true;
        }
        Self {
            slots: recipe,
            incomplete,
        }
    }
}

pub fn evaluate_mines(db: &ExpedDb, mines: &[Mine]) -> Evaluation {
    let mut chain = Vec::new();
    for mine in mines {
        if let MineKind::Normal(stones) = &mine.kind {
            for stone in stones.iter().filter(|s| s.effective_active()) {
                chain.push(Relic::from_slots(db, &stone.runes));
            }
        }
    }
    evaluate(&chain)
}

#[derive(Default, Clone, Copy)]
struct Effects {
    mask: u64,
    loot: u64,
    danger: u64,
    max_danger: u64,
}

impl Effects {
    fn has(self, r: Rune) -> u64 {
        (self.mask >> r as u8) & 1
    }

    fn add(&mut self, r: Rune) {
        if self.has(r) == 0 {
            self.mask |= 1 << r as u8;
            let (w, d) = r.weights();
            self.loot += w;
            self.danger += d;
            self.max_danger = self.max_danger.max(d);
        }
    }

    fn wave(self) -> (u64, u64) {
        let h = |r| self.has(r);
        let p10 = 10 + 3 * h(Power);
        let rarity = Opulent.weights().0 * h(Opulent) + Bond.weights().0 * h(Bond);
        let targets = h(Time) + h(Oath) + h(Rebirth);
        let pairs = h(Adaptive) * h(Prismatic)
            + h(Cyclonic) * h(Toxic)
            + h(Oath) * h(Bond)
            + h(Lightning) * h(Electrocuting);
        let loot100 = p10 * (10 * self.loot + rarity * targets);
        let danger10 = p10 * (self.danger + 2 * self.max_danger + 5 * pairs);
        (loot100, danger10)
    }
}

fn totals<'a>(chain: impl IntoIterator<Item = &'a Relic>) -> (u64, u64) {
    let mut carry = Effects::default();
    let (mut x100, mut peak10) = (0, 0);
    for relic in chain {
        let mut active = carry;
        for (s, &(rune, crown)) in relic.slots.iter().enumerate() {
            if let Some(r) = rune {
                active.add(r);
                if crown {
                    carry.add(r);
                }
            }
            if s >= 1 {
                let (loot, danger) = active.wave();
                x100 += loot;
                peak10 = peak10.max(danger);
            }
        }
    }
    (x100, peak10)
}

fn duplicates(chain: &[Relic]) -> Vec<WastedDupe> {
    let mut result = Vec::new();
    let mut crowns = HashMap::new();
    let last = chain.iter().rposition(|r| !r.slots.is_empty());
    for (index, relic) in chain.iter().enumerate() {
        let i = index + 1;
        let mut local = HashMap::new();
        for (s, &(rune, crown)) in relic.slots.iter().enumerate() {
            let Some(code) = rune else { continue };
            let slot = s + 1;
            let first_local = *local.entry(code).or_insert((i, slot));
            let prior = crowns.get(&code).copied();
            if crown {
                crowns.entry(code).or_insert((i, slot));
            }
            let (reason, (first_i, first_slot)) = match prior {
                Some(pos) if crown => (DupeReason::RepeatCrown, pos),
                Some(pos) if pos.0 < i => (DupeReason::Inherited, pos),
                // Первая корона после локальной копии полезна для следующих камней.
                _ if first_local.1 < slot && (!crown || last == Some(index)) => {
                    (DupeReason::Local, first_local)
                }
                _ => continue,
            };
            result.push(WastedDupe {
                i,
                slot,
                code,
                first_i,
                first_slot,
                reason,
            });
        }
    }
    result
}

// Вызывается только для полных кандидатов на 1000. Не строит список советов.
fn ideal(chain: &[Relic], x100: u64) -> bool {
    if chain.len() < 7 || chain.iter().rev().take(3).any(|r| r.slots.len() < 7) {
        return false;
    }
    let mut carried = Effects::default();
    for (i, relic) in chain.iter().take(7).enumerate() {
        for &(rune, crown) in &relic.slots {
            if let (Some(r), true) = (rune, crown) {
                carried.add(r);
            }
        }
        if (i == 0 && carried.has(Opulent) == 0)
            || (i == 5
                && [Opulent, Power, Bond, Death]
                    .iter()
                    .any(|&r| carried.has(r) == 0))
            || (i == 6 && [Time, Oath, Rebirth].iter().any(|&r| carried.has(r) == 0))
        {
            return false;
        }
    }

    let mut order: Vec<_> = chain.iter().collect();
    for i in 0..order.len() {
        for j in i + 1..order.len() {
            order.swap(i, j);
            if totals(order.iter().copied()).0 > x100 {
                return false;
            }
            order.swap(i, j);
            if j == i + 1 {
                continue; // Соседний обмен уже проверяет обе вставки.
            }
            for (from, to) in [(i, j), (j, i)] {
                let r = order.remove(from);
                order.insert(to, r);
                if totals(order.iter().copied()).0 > x100 {
                    return false;
                }
                let r = order.remove(to);
                order.insert(from, r);
            }
        }
    }
    true
}

fn round_ratio(n: u128, d: u128) -> u16 {
    ((n + d / 2) / d) as u16
}

pub fn evaluate(chain: &[Relic]) -> Evaluation {
    let incomplete = chain.iter().any(|r| r.incomplete);
    let (x100, peak10) = totals(chain);
    let wasted_dupes = duplicates(chain);
    let loot_score = if x100 >= 5 * K * 100
        && !incomplete
        && !wasted_dupes
            .iter()
            .any(|d| d.reason == DupeReason::RepeatCrown)
        && ideal(chain, x100)
    {
        1000
    } else {
        let square = u128::from(x100).pow(2);
        round_ratio(999 * square, square + u128::from(100 * K).pow(2))
    };
    let tier = match loot_score {
        0..=199 => "D",
        200..=399 => "C",
        400..=549 => "B",
        550..=749 => "A",
        750..=899 => "S",
        _ => "S+",
    };
    Evaluation {
        x100,
        loot_score,
        tier,
        danger_score: round_ratio(100 * peak10 as u128, (peak10 + 450) as u128),
        wasted_dupes,
        incomplete,
        has_waves: chain.iter().any(|r| !r.slots.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exped_db::load_bytes;

    // Номера строк таблицы v1, минус отмечает корону.
    const A: &[&[i8]] = &[
        &[19, -20, 33, 17],
        &[16, -7, 8, 31],
        &[16, 27, -28, 22],
        &[21, 12, 20, 32, -10],
        &[7, 32, -9, 30, 8],
        &[16, -7, 5, 24, 22],
        &[6, 24, -3, 22, 1, 17],
        &[18, -5, 16, 8, 2, 4],
        &[8, 30, 21, 28, 2, 33, -3],
        &[33, 15, 10, 9, -2, 24, 5],
    ];
    const B: &[&[i8]] = &[
        &[23, 11, 29, -1],
        &[6, 24, -3, 17],
        &[4, 8, -2, 10],
        &[16, -5, 11, 28, 7],
        &[16, -6, 4, 7, 14],
        &[-4, 8, 2, 10, 15],
        &[16, -7, 27, 18, 2, 6],
        &[-8, 18, 3, 4, 2, 33, 23],
        &[16, 10, -12, 2, 1, 6],
        &[1, 2, -9, 7, 3, 10, 5, 4, 3],
        &[12, 3, 20, 17, 2, -10, 1, 16],
        &[4, 8, 2, 10, 15, 19, 18, 17, -28],
        &[-18, 3, 4, 7, 2, 15, 1, 19],
    ];

    fn chain(db: &ExpedDb, rows: &[&[i8]]) -> Vec<Relic> {
        rows.iter()
            .map(|row| {
                let slots: Vec<_> = row
                    .iter()
                    .map(|&v| {
                        let code = CODES[v.unsigned_abs() as usize - 1];
                        let hash = db.get_by_code(code).unwrap().code_hash;
                        SlotRune {
                            kind: SlotKind::Known(hash),
                            has_crown: v < 0,
                        }
                    })
                    .collect();
                Relic::from_slots(db, &slots)
            })
            .collect()
    }

    fn check(rows: &[Relic], expected: (u64, u16, &str, u16, usize, usize)) {
        let v = evaluate(rows);
        let repeats = v
            .wasted_dupes
            .iter()
            .filter(|d| d.reason == DupeReason::RepeatCrown)
            .count();
        assert!(!v.incomplete);
        assert_eq!(
            (
                v.x100,
                v.loot_score,
                v.tier,
                v.danger_score,
                v.wasted_dupes.len(),
                repeats
            ),
            expected
        );
    }

    #[test]
    fn covers_all_embedded_codes() {
        let (db, _) = load_bytes(None);
        assert_eq!(db.len(), CODES.len());
        for def in &db.runes {
            assert!(Rune::from_code(&def.code).is_some(), "{}", def.code);
        }
    }

    #[test]
    fn spec_a_and_swap() {
        let (db, _) = load_bytes(None);
        let mut a = chain(&db, A);
        check(&a, (175734, 516, "B", 72, 8, 2));
        a.swap(0, 6);
        check(&a, (211254, 606, "A", 72, 7, 2));
    }

    #[test]
    fn spec_b_and_reverse() {
        let (db, _) = load_bytes(None);
        let mut b = chain(&db, B);
        check(&b, (864436, 1000, "S+", 78, 29, 0));
        b.swap(10, 11);
        assert!(evaluate(&b).loot_score < 1000); // X > 5K, но есть выгодный обмен.
        b.swap(10, 11);
        b.reverse();
        check(&b, (399438, 846, "S", 76, 16, 0));
    }

    #[test]
    fn spec_repeated_bond_and_local_before_crown() {
        let (db, _) = load_bytes(None);
        let rows = chain(&db, &[&[6, 24, -3, 17], &[6, 24, -3, 17]]);
        check(&rows, (16700, 10, "D", 54, 1, 1));
        assert_eq!(
            evaluate(&rows).wasted_dupes,
            [WastedDupe {
                i: 2,
                slot: 3,
                code: Bond,
                first_i: 1,
                first_slot: 3,
                reason: DupeReason::RepeatCrown,
            }]
        );
        let rows = chain(&db, &[&[3, -3, -3], &[3, 3]]);
        let dupes = evaluate(&rows).wasted_dupes;
        assert_eq!(dupes.len(), 3);
        assert_eq!(dupes[0].reason, DupeReason::RepeatCrown);
        assert_eq!(dupes[1].reason, DupeReason::Inherited);
        assert!(dupes.iter().all(|d| d.first_slot == 2));
        assert_eq!(
            evaluate(&rows[..1]).wasted_dupes[0].reason,
            DupeReason::Local
        );
    }

    #[test]
    fn incomplete_and_empty_recipes() {
        let (db, _) = load_bytes(None);
        let empty = SlotRune {
            kind: SlotKind::Empty,
            has_crown: false,
        };
        let unknown = SlotRune {
            kind: SlotKind::Unknown,
            has_crown: false,
        };
        let known = SlotRune {
            kind: SlotKind::Known(db.runes[0].code_hash),
            has_crown: true,
        };
        let mut b = chain(&db, B);
        b.push(Relic::from_slots(&db, &[known, unknown]));
        let partial = evaluate(&b);
        assert!(partial.incomplete && partial.has_waves && partial.loot_score < 1000);
        let single = evaluate(&[Relic::from_slots(&db, &[empty, empty, known])]);
        assert!(single.incomplete && !single.has_waves);
        assert_eq!((single.loot_score, single.danger_score), (0, 0));
        assert!(Relic::from_slots(&db, &[known, empty, known]).incomplete);
        assert!(!Relic::from_slots(&db, &[known, known, empty]).incomplete);
        check(&[], (0, 0, "D", 0, 0, 0));
    }

    #[test]
    fn empty_crowns_and_eight_slot_partial_never_fake_score_or_1000() {
        let (db, _) = load_bytes(None);
        let empty = SlotRune { kind: SlotKind::Empty, has_crown: false };
        let empty_crown = SlotRune { kind: SlotKind::Empty, has_crown: true };
        let unk_crown = SlotRune { kind: SlotKind::Unknown, has_crown: true };
        let r1 = SlotRune { kind: SlotKind::Known(db.get_by_code("RemnantRuneOpulent").unwrap().code_hash), has_crown: false };
        let r2 = SlotRune { kind: SlotKind::Known(db.get_by_code("RemnantRareRuneBond").unwrap().code_hash), has_crown: true };

        // Полностью пустой реликт с пустой короной -> 0 баллов, incomplete, has_waves=false
        let all_empty = evaluate(&[Relic::from_slots(&db, &[empty, empty_crown, empty, empty])]);
        assert!(all_empty.incomplete && !all_empty.has_waves);
        assert_eq!((all_empty.x100, all_empty.loot_score, all_empty.danger_score), (0, 0, 0));

        // 8-слотовый камень с 2 коронами (пустая на #3 + заполненная на #6) -> incomplete, без фейкового балла
        let eight_partial = evaluate(&[Relic::from_slots(
            &db,
            &[empty, empty, empty_crown, empty, empty, r2, empty, empty],
        )]);
        assert!(eight_partial.incomplete && !eight_partial.has_waves);
        assert_eq!((eight_partial.x100, eight_partial.loot_score, eight_partial.danger_score), (0, 0, 0));

        // 8-слотовый камень с 2 заполненными рунами + пустой короной в хвосте -> incomplete и < 1000 даже поверх идеальной цепи B
        let mut b = chain(&db, B);
        b.push(Relic::from_slots(
            &db,
            &[r1, r2, empty, empty, empty, empty_crown, empty, empty],
        ));
        let with_empty_crown = evaluate(&b);
        assert!(with_empty_crown.incomplete);
        assert!(with_empty_crown.loot_score < 1000);

        // `?` с короной в цепочке B тоже даёт incomplete и запрещает 1000
        let mut b2 = chain(&db, B);
        b2.push(Relic::from_slots(&db, &[unk_crown, r1, r2]));
        let with_unk_crown = evaluate(&b2);
        assert!(with_unk_crown.incomplete);
        assert!(with_unk_crown.loot_score < 1000);
    }
}
