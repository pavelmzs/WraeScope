use crate::*;

fn pattern(x: f32, y: f32) -> bool {
    // Non-periodic arrangement of elliptical rooms with different aspect ratios.
    let i = (x / 82.).round();
    let j = (y / 73.).round();
    let phase = i * 5.2 + j * 3.1 + i * j * 1.6;
    let dx = x - i * 82. - phase.sin() * 12.;
    let dy = y - j * 73. - (phase * 3.2).cos() * 10.;
    let r = 21. + 5. * (phase * 1.8).sin();
    (dx.hypot(dy * (1.2 + 0.4 * phase.cos())) - r).abs() < 1.05
}
fn scene(mode: ViewMode, center: Point, s: f32) -> Terrain {
    let (w, h) = if mode == ViewMode::Minimap {
        (180, 180)
    } else {
        (560, 448)
    };
    let origin = (-(w as f32) / 2., -(h as f32) / 2.);
    let data = (0..w * h)
        .map(|i| {
            let x = (origin.0 + (i % w) as f32 + 0.5) / s + center.0 / 2.;
            let y = (origin.1 + (i / w) as f32 + 0.5) / s + center.1 / 2.;
            if pattern(x, y) {
                255
            } else {
                0
            }
        })
        .collect();
    Terrain::new(mode, (w, h), origin, data, vec![255; w * h]).unwrap()
}
fn check(r: &Location, p: Point, scale: f32) {
    let (x, y) = r.pose.view_center_world;
    println!(
        "target {p:?} {scale}, found {:?} {:?} score {} ratio {}",
        r.pose, r.status, r.score, r.peak_ratio
    );
    assert_eq!(r.status, TrackStatus::Locked);
    assert!((x - p.0).hypot(y - p.1) <= 2.);
    assert!((r.pose.scale - scale).abs() < 0.012);
}
#[test]
fn zoom_and_translation() {
    let map = CanonicalMap::seed(&scene(ViewMode::TabMap, (0., 0.), 1.)).unwrap();
    for (mode, p, s) in [
        (ViewMode::TabMap, (91., -65.), 1.23),
        (ViewMode::TabMap, (-116., 51.), 0.84),
        (ViewMode::TabMap, (166., -120.), 1.),
        (ViewMode::Minimap, (-31., 46.), 0.4),
        (ViewMode::Minimap, (45., -32.), 0.61),
        (ViewMode::Minimap, (87., 51.), 0.8),
        (ViewMode::Minimap, (150., -10.), 1.025),
        (ViewMode::TabMap, (82., -66.), 1.015),
    ] {
        let q = scene(mode, p, s);
        check(&localize(&map, &q, Hint::default()), p, s);
    }
}

#[test]
fn gate_snapshot_and_hints() {
    let mut map = CanonicalMap::seed(&scene(ViewMode::TabMap, (0., 0.), 1.)).unwrap();
    let path = std::env::temp_dir().join(format!("wraemap-{}.wrm", std::process::id()));
    map.save(&path).unwrap();
    let before = CanonicalMap::load(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(map == before);
    let q = scene(ViewMode::Minimap, (64., -16.), 0.8);
    let good = localize(
        &map,
        &q,
        Hint {
            hint_pos: Some((60., -20.)),
            hint_scale: Some(0.8),
        },
    );
    check(&good, (64., -16.), 0.8);
    assert!(good.local_search);
    let mut failed = localize(
        &map,
        &q,
        Hint {
            hint_pos: Some((8000., -4000.)),
            hint_scale: Some(1.),
        },
    );
    assert!(!failed.local_search);
    check(&failed, (64., -16.), 0.8);
    for status in [TrackStatus::Lost, TrackStatus::Uncertain] {
        failed.status = status;
        assert!(!map.integrate(&q, &failed));
    }
    for fill in [0, 255] {
        let mut empty = q.clone();
        empty.walls.fill(fill);
        assert!(CanonicalMap::seed(&empty).is_err());
        assert_eq!(
            localize(&map, &empty, Hint::default()).status,
            TrackStatus::Uncertain
        );
        assert!(!map.integrate(&empty, &good));
    }
    assert!(before == map);
    assert!(map.integrate(&q, &good));
    assert!(map.cells().iter().any(|c| c.hits == 2));
    assert!(map
        .cells()
        .iter()
        .all(|c| c.hits <= c.observed && c.observed <= 2));
    assert!(map.heap_bytes() < 5 * 1024 * 1024);
}

#[test]
fn periodic_corridor_is_ambiguous() {
    let corridor = |w: usize| {
        let vals = (0..w * 192)
            .map(|i| {
                let (x, y) = ((i % w % 64) as i32, (i / w) as i32);
                if (y - 48).abs() < 2
                    || (y - 136).abs() < 2
                    || ((x - 32).abs() < 2 && y > 50 && y < 100)
                {
                    255
                } else {
                    0
                }
            })
            .collect();
        Terrain::new(
            ViewMode::TabMap,
            (w, 192),
            (-(w as f32) / 2., -96.),
            vals,
            vec![255; w * 192],
        )
        .unwrap()
    };
    let mut m = CanonicalMap::seed(&corridor(640)).unwrap();
    let q = corridor(256);
    let r = localize(&m, &q, Hint::default());
    assert!(
        r.peak_ratio < 1.05 && r.score > 0.85,
        "{} {}",
        r.score,
        r.peak_ratio
    );
    assert_eq!(r.status, TrackStatus::Uncertain);
    assert!(!m.integrate(&q, &r));
}
#[test]
fn anchors_follow_view_not_player() {
    let mut anchors = AnchorStore::default();
    let p = (22., -56.);
    for (i, pose) in [
        Pose::new(ViewMode::TabMap, (-19., 8.), 1.28),
        Pose::new(ViewMode::Minimap, (65., -4.), 0.46),
    ]
    .into_iter()
    .enumerate()
    {
        let pose = pose.with_player_offset((10., 19.));
        let (x, y) = world_to_screen(pose, p.0, p.1, 3840, 2160);
        let point = screen_to_world(pose, x, y, 3840, 2160);
        assert!((point.0 - p.0).hypot(point.1 - p.1) < 0.001);
        match anchors.upsert(point, 1.) {
            UpsertResult::Inserted { id: 0 } => assert_eq!(i, 0),
            UpsertResult::MatchedExisting { id: 0, dist } => assert!(i == 1 && dist < 0.001),
            _ => panic!("duplicate landmark"),
        }
    }
}

fn render(h: usize, shift: Point, noisy: bool) -> Terrain {
    let w = h * 16 / 9;
    let mut rgb = Vec::with_capacity(w * h * 3);
    let mut state = 11u32;
    let mut rng = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 8) as f32 / 16777216.
    };
    let mut blobs = Vec::new();
    for _ in 0..10 {
        blobs.push((rng() * 690. - 310., rng() * 480. - 251., 75. + rng() * 25.))
    }
    let mut hidden = 0;
    let mut total = 0;
    for j in 0..h {
        let y = (j as f32 + 0.5) * 720. / h as f32 - 360.;
        for i in 0..w {
            let x = (i as f32 + 0.5) * 720. / h as f32 - 640.;
            let wall = pattern(x + shift.0 / 2., y + shift.1 / 2.);
            let bg = 25. + 15. * (x * 0.08 + y * 0.03).sin();
            let base = if wall {
                [104., 104., 142.]
            } else {
                [bg * 1.2, bg, bg * 0.8]
            };
            let covered = noisy
                && blobs
                    .iter()
                    .any(|&(a, b, r)| (x - a).powi(2) + (y - b).powi(2) < r * r);
            if crate::extract::tab_roi((i * 720 / h) as f32 / 1280., (j * 720 / h) as f32 / 720.) {
                total += 1;
                if covered {
                    hidden += 1
                }
            }
            if covered {
                rgb.extend([255, 145 + (rng() * 100.) as u8, 35])
            } else {
                rgb.extend(base.map(|v| {
                    if noisy {
                        (v * 0.72 + 61. + rng() * 12. - 6.) as u8
                    } else {
                        v as u8
                    }
                }))
            }
        }
    }
    if noisy {
        let fraction = hidden as f32 / total as f32;
        println!("occluded fraction of valid ROI {fraction}");
        assert!(fraction >= 0.30)
    }
    Contours
        .extract(
            Frame {
                rgb: &rgb,
                width: w,
                height: h,
            },
            None,
        )
        .unwrap()
}
#[test]
fn noisy_occluded_rgb_across_resolutions() {
    let t = render(720, (0., 0.), false);
    assert_eq!(t.mode, ViewMode::TabMap);
    let m = CanonicalMap::seed(&t).unwrap();
    let p = (82., -44.);
    let q = render(2160, p, true);
    assert_eq!(q.mode, ViewMode::TabMap);
    check(&localize(&m, &q, Hint::default()), p, 1.);
}
#[test]
fn mask_intersection_and_capacity_limit() {
    let mut t = scene(ViewMode::TabMap, (0., 0.), 1.);
    for y in 0..t.height {
        for x in 0..t.width / 4 {
            t.valid[y * t.width + x] = 0;
            t.walls[y * t.width + x] = 0;
        }
    }
    let mut m = CanonicalMap::seed(&t).unwrap();
    let mut q = scene(ViewMode::TabMap, (0., 0.), 1.);
    for i in 0..q.walls.len() {
        if t.valid[i] == 0 {
            q.walls[i] = if i % 4 == 0 { 255 } else { 0 }
        }
        if i % q.width >= q.width * 3 / 4 {
            q.valid[i] = 0;
            q.walls[i] = 0
        }
    }
    let mut r = localize(&m, &q, Hint::default());
    check(&r, (0., 0.), 1.);
    assert!(r.score > 0.98 && (r.overlap_ratio - 2. / 3.).abs() < 0.001);
    let bytes = m.heap_bytes();
    r.pose.view_center_world = (12000., 0.);
    assert!(!m.integrate(&q, &r));
    assert_eq!(bytes, m.heap_bytes());
    assert!(m.cells().iter().all(|c| c.observed <= 1));
}

#[test]
fn blank_and_mini_rgb() {
    for h in [720, 1440, 2160] {
        let w = h * 16 / 9;
        let mut rgb = vec![31; w * h * 3];
        let frame = |rgb| Frame {
            width: w,
            height: h,
            rgb,
        };
        let blank = Contours.extract(frame(&rgb), None).unwrap();
        assert_eq!(blank.mode, ViewMode::Unknown);
        assert!(CanonicalMap::seed(&blank).is_err());
        for j in 0..h / 4 {
            for i in w - h / 4..w {
                let x = 95. + (i as f32 + 0.5 - w as f32) * 720. / h as f32;
                let y = (j as f32 + 0.5) * 720. / h as f32 - 95.;
                if pattern(x, y) {
                    let k = (j * w + i) * 3;
                    rgb[k..k + 3].copy_from_slice(&[105, 105, 141]);
                }
            }
        }
        let mini = Contours
            .extract(
                Frame {
                    width: w,
                    height: h,
                    rgb: &rgb,
                },
                None,
            )
            .unwrap();
        assert_eq!(mini.mode, ViewMode::Minimap);
        assert!(mini.usable());
    }
}

#[test]
fn minimap_marker_overrides_dense_central_effects() {
    let (w, h) = (1280, 720);
    let mut rgb = vec![31; w * h * 3];
    let detect = |pixels: &[u8], hint| {
        Contours
            .extract(
                Frame {
                    width: w,
                    height: h,
                    rgb: pixels,
                },
                hint,
            )
            .unwrap()
    };
    // Many more central strokes than corner walls, as in the explosion.
    for x in (450..800).step_by(20).chain([1130, 1220]) {
        let rows = if x < 800 { 150..450 } else { 20..160 };
        for y in rows {
            let i = 3 * (y * w + x);
            rgb[i..i + 3].copy_from_slice(&[104, 104, 142]);
        }
    }
    assert_eq!(detect(&rgb, None).mode, ViewMode::TabMap);
    for y in 92..98 {
        for x in [w - 98 + (y - 92), w - 93 - (y - 92)] {
            let i = 3 * (y * w + x);
            rgb[i..i + 3].copy_from_slice(&[204, 94, 31]);
        }
    }
    let mini = detect(&rgb, None);
    assert_eq!(mini.mode, ViewMode::Minimap);
    assert!(mini.usable());
    let forced = detect(&rgb, Some(ViewMode::TabMap));
    assert_eq!(forced.mode, ViewMode::TabMap);
    assert_eq!(forced.stats.auto_mode, ViewMode::Minimap);
}

#[test]
fn decay_transient_evidence() {
    let t = scene(ViewMode::Minimap, (0., 0.), 1.);
    let mut noisy = t.clone();
    let k = t.walls.iter().position(|&v| v == 0).unwrap();
    noisy.walls[k] = 255;
    let mut map = CanonicalMap::seed(&noisy).unwrap();
    let r = localize(&map, &t, Hint::default());
    for _ in 0..12 {
        assert!(map.integrate(&t, &r))
    }
    let c = map.cells().iter().find(|c| c.hits == 1).unwrap();
    assert!(c.wall < 20 && c.observed == 13);
    assert!(map.cells().iter().any(|c| c.wall == 255 && c.hits == 13));
}

#[test]
fn mini_to_tab_edge_and_bridge() {
    let a = scene(ViewMode::Minimap, (0., 0.), 1.);
    let b = scene(ViewMode::Minimap, (800., 0.), 1.);
    let bridge = scene(ViewMode::TabMap, (400., 0.), 1.);
    let map = CanonicalMap::seed(&a).unwrap();
    let edge = localize(&map, &bridge, Hint::default());
    check(&edge, (400., 0.), 1.);
    assert!(edge.pose.view_center_world.0 > map.size().0 as f32);
    let no = localize(&map, &b, Hint::default());
    assert_ne!(no.status, TrackStatus::Locked);
    assert!((0.90..=1.12).contains(&no.pose.scale));
    let mut session = WraeMapSession::new(4.).unwrap();
    for (id, q) in [(0, &a), (1, &b)] {
        let result = session.ingest(q).unwrap();
        assert!(result.created);
        assert_eq!(result.cluster_id, id);
        session.upsert_pin(id, (30., -18.)).unwrap();
    }
    // A prior observation of the first relic expressed in the other world.
    session.upsert_pin(1, (-769., -18.)).unwrap();
    let path = std::env::temp_dir().join(format!("bridge-{}.wrs", std::process::id()));
    session.save(&path).unwrap();
    let mut restored = WraeMapSession::load(&path).unwrap();
    assert_eq!(session.stats(), restored.stats());
    std::fs::remove_file(path).unwrap();
    let result = restored.ingest(&bridge).unwrap();
    assert_eq!(result.cluster_id, 0);
    assert_eq!(result.merged.len(), 1);
    assert_eq!(result.merged[0].pin_ids, [1, 0]);
    assert_eq!(restored.stats().clusters, 1);
    let merged = restored.cluster(0).unwrap();
    assert_eq!(merged.pins.len(), 2);
    for (i, target) in [(0, 30.), (1, 830.)] {
        let (x, y) = merged.pins.get(i).unwrap();
        assert!((x - target).hypot(y + 18.) <= 2.);
    }
    assert!(merged.map.cells().iter().all(|c| c.observed <= 2));
    check(&localize(&merged.map, &b, Hint::default()), (800., 0.), 1.);
}

#[test]
fn scaled_merge_is_atomic_and_preserves_counts() {
    let mut session = WraeMapSession::new(3.).unwrap();
    for (id, x) in [(0, 0.), (1, 800.)] {
        session
            .ingest(&scene(ViewMode::Minimap, (x, 0.), 1.))
            .unwrap();
        session.upsert_pin(id, (10., 20.)).unwrap();
    }
    session.upsert_pin(1, (10., 20.)).unwrap();
    session.upsert_pin(1, (-10., -10.)).unwrap();
    let tr = Transform {
        dx: -3.,
        dy: -4.,
        scale: 1.25,
    };
    let before = session.stats();
    assert!(session
        .merge_clusters(0, 1, Transform { dx: 50000., ..tr })
        .is_err());
    assert_eq!(session.stats(), before);
    let merged = session.merge_clusters(0, 1, tr).unwrap();
    assert_eq!(merged.pin_ids, [0, 1]);
    let c = session.cluster(0).unwrap();
    assert_eq!(c.pins.get(1), Some((-15.5, -16.5)));
    let p = c.pins.get(0).unwrap();
    assert!((p.0 - 9.666667).hypot(p.1 - 20.666667) < 0.001);
    assert!(c.map.cells().iter().any(|c| c.observed == 2));
    let src = Pose::new(ViewMode::Minimap, (20., 40.), 1.);
    let dst = Pose::new(ViewMode::Minimap, (22., 46.), 0.8);
    assert_eq!(Transform::between(src, dst), tr);
}

#[test]
fn offsets_and_invalid_frames() {
    for h in [720, 1440, 2160] {
        let d = mini_offset(h);
        let pose = Pose::calibrated(ViewMode::Minimap, (-2., -20.), 1.);
        assert_eq!(pose.player_world, (0., 0.));
        let (x, y) = world_to_screen(pose, 0., 0., h * 16 / 9, h);
        let r = h as f32 * 95. / 720.;
        assert_eq!((x + d.0, y + d.1), ((h * 16 / 9) as f32 - r, r));
    }
    let mut s = WraeMapSession::default();
    let mut q = scene(ViewMode::Minimap, (0., 0.), 1.);
    q.walls.fill(0);
    assert!(s.ingest(&q).is_err());
    assert_eq!(s.stats(), SessionStats::default());
}

#[test]
fn scaled_edge_and_reverse_direction() {
    let mini = scene(ViewMode::Minimap, (0., 0.), 1.);
    let map = CanonicalMap::seed(&mini).unwrap();
    for (center, zoom) in [((-490., 318.), 0.8), ((-365., -180.), 1.23)] {
        let tab = scene(ViewMode::TabMap, center, zoom);
        let r = localize(&map, &tab, Hint::default());
        check(&r, center, zoom);
        let back = CanonicalMap::seed(&tab).unwrap();
        check(
            &localize(&back, &mini, Hint::default()),
            (-center.0 * zoom, -center.1 * zoom),
            1. / zoom,
        );
    }
}

#[test]
fn short_arc_confidence_recovers_after_confirmation() {
    let mut t = scene(ViewMode::TabMap, (0., 0.), 1.);
    t.walls[200 * t.width..220 * t.width].fill(0);
    for (x, y, len) in [(265, 210, 38), (120, 210, 38)] {
        let i = y * t.width + x;
        t.walls[i..i + len].fill(240);
    }
    let mut map = CanonicalMap::seed(&t).unwrap();
    let index = |x: i32| ((-14 - map.y) as usize) * map.w + (x - map.x) as usize;
    let (center, outer) = (index(0), index(-150));
    assert_eq!(map.cells[center].wall, 96);
    assert_eq!(map.cells[outer].wall, 240);
    let lock = localize(&map, &t, Hint::default());
    assert!(map.integrate(&t, &lock));
    assert_eq!(map.cells[center].hits, 2);
    assert_eq!(map.cells[center].wall, 168);
}

#[test]
fn canonical_cleanup_and_overlap_gate() {
    let mut t = scene(ViewMode::Minimap, (0., 0.), 1.);
    t.walls.fill(0);
    for y in 25..150 {
        t.walls[y * t.width + 25] = 255;
    }
    t.walls[50 * t.width + 100] = 255;
    let m = CanonicalMap::seed(&t).unwrap();
    assert_eq!(m.cells.iter().filter(|c| c.wall > 0).count(), 125);
    let tab = scene(ViewMode::TabMap, (0., 0.), 1.);
    let m = CanonicalMap::seed(&tab).unwrap();
    let mut r = localize(&m, &tab, Hint::default());
    r.overlap_ratio = 0.25;
    r.peak_ratio = 4.;
    assert!(r.confident());
    r.score = 0.79;
    assert!(!r.confident());
    r.score = 0.90;
    r.peak_ratio = 3.99;
    assert!(!r.confident());
    r.peak_ratio = 6.;
    r.overlap_ratio = 0.19;
    assert!(!r.confident());
}

#[test]
fn toolbar_and_caption_do_not_become_walls() {
    let (w, h) = (1280, 720);
    let mut rgb = vec![0; w * h * 3];
    let mut paint = |x: usize, y: usize, color: [u8; 3]| {
        let k = 3 * (y * w + x);
        rgb[k..k + 3].copy_from_slice(&color);
    };
    for y in 0..27 {
        for x in w - 185..w {
            paint(x, y, [34, 40, 52]);
        }
    }
    for y in 8..155 {
        paint(w - 95, y, [104, 104, 142]);
    }
    for x in w - 120..w - 70 {
        if x % 4 != 1 {
            paint(x, 85, [210, 210, 210]);
        }
    }
    let t = Contours
        .extract(
            Frame {
                width: w,
                height: h,
                rgb: &rgb,
            },
            Some(ViewMode::Minimap),
        )
        .unwrap();
    assert!(t.valid[..23 * 180].iter().all(|&v| v == 0));
    assert!(t.walls[..23 * 180].iter().all(|&v| v == 0));
    assert_eq!(t.valid[80 * 180 + 90], 0);
    assert_eq!(t.walls[80 * 180 + 90], 0);
    assert_ne!(t.walls[81 * 180 + 90], 0);
    assert!(!crate::extract::tab_roi(0.88, 0.45));
    assert!(crate::extract::tab_roi(0.73, 0.45));
}
