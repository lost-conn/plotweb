use std::time::Instant;

use super::super::connections::tests::{made_up, parts, read_all};
use super::super::connections::{around, Ask};
use super::*;

fn drawn(web: &Web, ask: &Ask, width: f32) -> Fan {
    fan(web, &around(web, &vec![true; web.dots.len()], ask), width)
}

fn busy() -> (Web, Ask) {
    let web = made_up(150);
    let center = web.busiest().unwrap();
    (web, Ask { center, ..Ask::default() })
}

#[test]
fn the_form_goes_by_the_width_alone() {
    assert_eq!([1400.0, 900.0, 899.0, 560.0, 559.0, 320.0].map(form), [
        Form::Wide,
        Form::Wide,
        Form::Side,
        Form::Side,
        Form::List,
        Form::List
    ]);
}

#[test]
fn every_line_ends_at_its_name_and_nothing_overlaps_in_any_form() {
    let (web, ask) = busy();
    for width in [560.0, 640.0, 899.0, 900.0, 1000.0, 1300.0, 2400.0] {
        let f = drawn(&web, &ask, width);
        assert!(f.width <= width - MARGINS + 0.5);
        for rows in [&f.left, &f.right] {
            for pair in rows.windows(2) {
                assert_eq!(pair[0].y + pair[0].h, pair[1].y);
            }
        }
        let names = f.left.iter().chain(&f.right).filter(|r| matches!(r.item, Item::Name { .. })).count();
        assert_eq!(f.edges.len(), names);
        let (card, w) = f.card;
        if f.form == Form::Wide {
            assert!(f.left_at.1 < card && card + w < f.right_at.0);
        } else {
            assert!(f.left.is_empty() && w < f.right_at.0);
        }
        assert!(f.right_at.1 > 200.0, "room for the names at {width}: {:?}", f.right_at);
        for e in &f.edges {
            let row = f.row(&web.dot(e.dot).key).unwrap();
            assert!(e.d.ends_with(&format!("{:.1}", row.y + row.h / 2.0)), "{} for {row:?}", e.d);
        }
    }
    let list = drawn(&web, &ask, 390.0);
    assert!(list.edges.is_empty() && list.left.is_empty() && !list.right.is_empty());
}

#[test]
fn a_row_keeps_its_key_when_a_name_above_it_unfolds() {
    let (web, ask) = busy();
    let groups = around(&web, &vec![true; web.dots.len()], &ask);
    let most = groups[0].entries.iter().max_by_key(|e| e.others).unwrap();
    assert!(most.others > UNFOLDS);
    let open = Ask { unfolded: [most.dot].into(), ..ask.clone() };
    let (before, after) = (drawn(&web, &ask, 1200.0), drawn(&web, &open, 1200.0));
    let keys = |f: &Fan| f.left.iter().map(|r| r.key.clone()).collect::<HashSet<_>>();
    assert!(keys(&before).is_subset(&keys(&after)));
    // Six of them, and the way to the rest.
    assert_eq!(after.left.len(), before.left.len() + UNFOLDS + 1);
    assert_eq!(keys(&after).len(), after.left.len(), "no key twice");
    let deeper = after.left.iter().find_map(|r| match r.item {
        Item::Deeper { of, n } => Some((of, n)),
        _ => None,
    });
    assert_eq!(deeper, Some((most.dot, most.others - UNFOLDS)));
}

#[test]
fn the_arrows_walk_a_column_and_cross_to_the_other() {
    let (web, ask) = busy();
    let f = drawn(&web, &ask, 1200.0);
    let first = f.first().unwrap().to_string();
    assert_eq!(first, f.left[1].key, "a heading is no stop");
    assert_eq!(f.step(&first, Step::Up), None);
    let second = f.step(&first, Step::Down).unwrap();
    assert_eq!(f.step(second, Step::Up), Some(first.as_str()));
    let across = f.step(&first, Step::Right).unwrap();
    assert!(f.right.iter().any(|r| r.key == across));
    assert!(f.left.iter().any(|r| r.key == f.step(across, Step::Left).unwrap()));
    assert_eq!(f.step(across, Step::Right), None);
    let last = f.step(&first, Step::Last).unwrap();
    assert_eq!(f.step(last, Step::First), Some(first.as_str()));
    assert_eq!(f.step("gone", Step::Down), None);
    // Every stop is reached by going down.
    let mut at = first.clone();
    let mut n = 1;
    while let Some(next) = f.step(&at, Step::Down) {
        at = next.to_string();
        n += 1;
    }
    assert_eq!(n, f.left.iter().filter(|r| r.stops()).count());
}

/// Each note's cell by id.
fn cells(web: &Web) -> HashMap<String, Cell> {
    places(web).into_iter().enumerate().filter_map(|(i, c)| Some((web.dot(i).key.clone(), c?))).collect()
}

#[test]
fn the_same_project_is_the_same_map_whatever_order_it_is_read_in() {
    let (mut notes, scenes) = parts(150);
    let map = cells(&read_all(&notes, &scenes));
    assert_eq!(map.len(), 150);
    assert_eq!(map.values().collect::<HashSet<_>>().len(), 150, "a cell each");
    notes.reverse();
    assert_eq!(cells(&read_all(&notes, &scenes)), map, "the binder's order does not matter");
}

#[test]
fn one_more_note_moves_no_other() {
    let (notes, scenes) = parts(151);
    // The scenes that do not have the last note on their card.
    let last = notes.last().unwrap().id.clone();
    let scenes: Vec<_> = scenes
        .into_iter()
        .filter(|s| s.pov_id.as_ref() != Some(&last) && !s.cast.contains(&last))
        .collect();
    let before = cells(&read_all(&notes[..150], &scenes));
    let mut more = notes.clone();
    // An event that names five of the others, which it joins to each other.
    more[150].span = Some(plotweb_common::TimeSpan::at(plotweb_common::TimePoint::base_unit(4)));
    more[150].links.refs = [3, 20, 41, 77, 140]
        .map(|i| plotweb_common::NoteLink {
            text: String::new(),
            target: plotweb_common::LinkTarget::Note,
            id: Some(notes[i].id.clone()),
        })
        .to_vec();
    let mut after = cells(&read_all(&more, &scenes));
    assert!(after.remove(&last).is_some());
    assert_eq!(after, before);
}

#[test]
fn no_name_on_the_map_meets_another_or_a_dot() {
    let web = made_up(150);
    let kept = vec![true; web.dots.len()];
    let at = places(&web);
    let m = map(&web, &at, &kept);
    let rect = |(x, y, w): Label| Rect { x, y, w, h: LABEL_H };
    let labels: Vec<(usize, Rect)> = m.spots.iter().filter_map(|s| Some((s.dot, rect(s.label?)))).collect();
    assert!(labels.len() > 90, "most are named: {}", labels.len());
    for (i, (_, a)) in labels.iter().enumerate() {
        assert!(a.x >= 0.0 && a.x + a.w <= m.width && a.y >= 0.0 && a.y + LABEL_H <= m.height);
        assert!(labels[i + 1..].iter().all(|(_, b)| !a.meets(b)));
        for s in &m.spots {
            assert!(!a.meets(&Rect { x: s.x - DOT, y: s.y - DOT, w: 2.0 * DOT, h: 2.0 * DOT }));
        }
    }
    // Pointing at any dot names it, and names none on top of another.
    for s in &m.spots {
        let l = lit(&web, &m, s.dot);
        assert!(s.label.is_some() || l.names.iter().any(|(d, _)| *d == s.dot));
        assert_eq!(l.dots.len(), web.near(s.dot).iter().filter(|&&o| web.dot(o).note.is_some()).count() + 1);
        let own = |d: usize| labels.iter().find(|(l, _)| *l == d).map(|(_, r)| *r);
        let all: Vec<Rect> =
            l.dots.iter().filter_map(|&d| own(d)).chain(l.names.iter().filter(|(d, _)| *d != s.dot).map(|(_, r)| rect(*r))).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| !a.meets(b)));
        }
    }
}

#[test]
fn a_filter_leaves_the_rest_of_the_map_where_it_was() {
    let web = made_up(150);
    let at = places(&web);
    let whole = map(&web, &at, &vec![true; web.dots.len()]);
    let half: Vec<bool> = (0..web.dots.len()).map(|i| i % 2 == 0).collect();
    let some = map(&web, &at, &half);
    assert_eq!((some.width, some.height), (whole.width, whole.height));
    for s in &some.spots {
        assert!(half[s.dot]);
        let same = whole.spots.iter().find(|w| w.dot == s.dot).unwrap();
        assert_eq!((s.x, s.y), (same.x, same.y));
    }
}

#[test]
fn every_dot_of_the_map_is_reached_by_the_arrows() {
    let web = made_up(150);
    let m = map(&web, &places(&web), &vec![true; web.dots.len()]);
    let mut seen = HashSet::from([m.spots[0].dot]);
    let mut next = vec![m.spots[0].dot];
    while let Some(at) = next.pop() {
        for step in [Step::Up, Step::Down, Step::Left, Step::Right] {
            if let Some(to) = m.step(at, step)
                && seen.insert(to)
            {
                next.push(to);
            }
        }
    }
    assert_eq!(seen.len(), m.spots.len());
}

#[test]
fn an_empty_project_is_an_empty_picture() {
    let web = Web::default();
    assert!(places(&web).is_empty());
    assert!(map(&web, &[], &[]).spots.is_empty());
}

/// Not a benchmark: a debug build on a loaded machine must still be far from noticed.
#[test]
fn a_large_project_is_worked_out_in_no_time() {
    for n in [150, 600] {
        let (notes, scenes) = parts(n);
        let t = Instant::now();
        let web = read_all(&notes, &scenes);
        let read = t.elapsed();
        let ask = Ask { center: web.busiest().unwrap(), ..Ask::default() };
        let t = Instant::now();
        let kept = vec![true; web.dots.len()];
        let f = fan(&web, &around(&web, &kept, &ask), 1200.0);
        let one = t.elapsed();
        let t = Instant::now();
        let at = places(&web);
        let placed = t.elapsed();
        let t = Instant::now();
        let m = map(&web, &at, &kept);
        let mapped = t.elapsed();
        println!(
            "{n} notes, {} scenes: read {read:?}, one note {one:?} ({} rows), places {placed:?}, map {mapped:?} ({} of {} named)",
            scenes.len(),
            f.left.len() + f.right.len(),
            m.spots.iter().filter(|s| s.label.is_some()).count(),
            m.spots.len(),
        );
        assert!((read + one).as_millis() < 1500 && (placed + mapped).as_secs() < 20);
    }
}
