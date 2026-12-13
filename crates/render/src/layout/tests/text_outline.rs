//! An outline along a layout text's letters, and letters without a fill (#3459).

use super::*;
use rustgis_map::layout::{TextFill, TextOutline};

const MAGENTA: Rgba = Rgba::rgb(255, 0, 255);

/// A 60 × 40 mm white page with a black 80 pt "H", outlined in magenta `width` points wide when
/// given, filled as `fill`. At 80 points its stems are wide enough to have an inside in the
/// built-in face, the lightest a test may draw in.
fn page(outline: Option<f64>, fill: TextFill) -> Layout {
    let mut l = Layout::new("Outline", 60.0, 40.0);
    l.paper = Some(Rgba::rgb(255, 255, 255));
    let mut kind = ElementKind::text("H", 80.0, Rgba::rgb(0, 0, 0), true);
    if let ElementKind::Text { outline: o, fill: f, .. } = &mut kind {
        *o = outline.map(|width| TextOutline::new(MAGENTA, width));
        *f = fill;
    }
    l.add("Title", (5.0, 2.0, 50.0, 36.0), kind);
    l
}

/// What each pixel of the page at 144 dpi is: 'k' black, 'm' magenta, 'w' white, '.' between.
fn inks(l: &Layout) -> (u32, Vec<char>) {
    let pm = render(l, &mut [], 144.0, &PageInfo::default()).unwrap();
    let ink = |p: &tiny_skia::PremultipliedColorU8| match (p.red(), p.green(), p.blue()) {
        (r, g, b) if r < 40 && g < 40 && b < 40 => 'k',
        (r, g, b) if r > 200 && g < 60 && b > 200 => 'm',
        (r, g, b) if r > 240 && g > 240 && b > 240 => 'w',
        _ => '.',
    };
    (pm.width(), pm.pixels().iter().map(ink).collect())
}

/// The pixels deep inside the plain letter: those whose every pixel within 3 across and down is
/// black.
fn inside(w: u32, plain: &[char]) -> Vec<usize> {
    let w = w as i64;
    let black = |i: i64| usize::try_from(i).is_ok_and(|i| plain.get(i) == Some(&'k'));
    let square = |i: i64| (-3..=3).all(|dy| (-3..=3).all(|dx| black(i + dy * w + dx)));
    (0..plain.len()).filter(|&i| square(i as i64)).collect()
}

#[test]
fn letters_without_a_fill_are_paper_inside_their_outline() {
    let (w, plain) = inks(&page(None, TextFill::Solid));
    let deep = inside(w, &plain);
    assert!(deep.len() > 50, "{}", deep.len());
    let (_, hollow) = inks(&page(Some(1.0), TextFill::None));
    // No black anywhere, paper deep inside the letter, and its outline drawn.
    assert!(!hollow.contains(&'k'));
    assert!(deep.iter().all(|&i| hollow.get(i) == Some(&'w')));
    assert!(hollow.iter().filter(|c| **c == 'm').count() > 100);
}

#[test]
fn an_outline_is_drawn_over_a_solid_fill_along_the_letters_edges() {
    let (w, plain) = inks(&page(None, TextFill::Solid));
    assert!(!plain.contains(&'m'));
    let (_, outlined) = inks(&page(Some(1.0), TextFill::Solid));
    // The letter stays black deep inside; the outline lies on its edges, never far outside it.
    assert!(inside(w, &plain).iter().all(|&i| outlined.get(i) == Some(&'k')));
    // Within 3 pixels across and down of a pixel the plain letter inks.
    let w = w as i64;
    let inked = |i: i64| usize::try_from(i).is_ok_and(|i| plain.get(i).is_some_and(|c| *c != 'w'));
    let near_ink = |i: usize| (-3..=3).any(|dy| (-3..=3).any(|dx| inked(i as i64 + dy * w + dx)));
    let magenta: Vec<usize> = (0..outlined.len()).filter(|&i| outlined.get(i) == Some(&'m')).collect();
    assert!(magenta.len() > 100 && magenta.iter().all(|&i| near_ink(i)), "{}", magenta.len());
}

#[test]
fn an_outline_is_as_wide_as_its_width() {
    let count = |width| inks(&page(Some(width), TextFill::None)).1.iter().filter(|c| **c == 'm').count();
    let (thin, thick) = (count(0.5), count(2.0));
    assert!(thick as f64 > 2.5 * thin as f64, "{thin} {thick}");
    // One past its range is drawn at its nearer end, and one that isn't a number at half a point.
    assert_eq!((count(50.0), count(f64::NAN)), (count(5.0), thin));
}

/// A vector export keeps the text as one run outlined, its outline as wide as its points make it
/// on the page; a halo's copy under it isn't outlined.
#[test]
fn an_outline_is_recorded_on_the_texts_own_run() {
    let mut l = page(Some(2.0), TextFill::None);
    l.paper = None;
    if let Some(ElementKind::Text { halo, .. }) = l.elements.first_mut().map(|e| &mut e.kind) {
        halo.on = true;
    }
    let id = l.elements[0].id;
    let env = Default::default();
    let (drawing, ..) = record_element(&l, id, &mut [], 72.0, (&PageInfo::default(), &env), &mut Vec::new(), &mut None).unwrap().unwrap();
    fn runs<'a>(items: &'a [crate::vector::Item], out: &mut Vec<&'a crate::vector::GlyphRun>) {
        for i in items {
            match i {
                crate::vector::Item::Glyphs(g) => out.push(g),
                crate::vector::Item::Group(g) => runs(&g.items, out),
                _ => {}
            }
        }
    }
    let (_, _, items) = drawing.finish();
    let mut found = Vec::new();
    runs(&items, &mut found);
    let [halo, text] = found.as_slice() else { panic!("a halo's copy and the text") };
    assert!(halo.halo.is_some() && halo.outline.is_none() && halo.filled());
    let o = text.outline.unwrap();
    // Two points at 72 dpi, two pixels (as a point is 1.33 of the page's 96ths), and no fill.
    assert!((o.width - 2.0).abs() < 0.01 && !o.fill && !text.filled(), "{o:?}");
    assert_eq!(o.color, tiny_skia::Color::from_rgba8(255, 0, 255, 255));
}

/// An SVG export keeps the text as `<text>`, its outline its stroke and its fill none.
#[test]
fn an_svg_text_has_its_outline_as_its_stroke() {
    let svg = |outline, fill| crate::svg::layout_svg(&page(outline, fill), &mut [], 72.0, &PageInfo::default()).unwrap().0;
    let text = |s: &str| s.split("<text ").nth(1).and_then(|t| t.split('>').next()).map(str::to_string).unwrap_or_else(|| panic!("{s}"));
    let hollow = text(&svg(Some(1.5), TextFill::None));
    // 1.5 points as the text's size is converted, in mm.
    let width = format!(r#"stroke-width="{}""#, (1.5 * 1.33 / PT_PER_MM * 1000.0).round() / 1000.0);
    assert!(hollow.contains(r#"fill="none""#) && hollow.contains(r##"stroke="#ff00ff""##) && hollow.contains(&width), "{hollow}");
    assert!(hollow.contains(r#"stroke-linejoin="round""#), "{hollow}");
    let solid = text(&svg(Some(1.5), TextFill::Solid));
    assert!(solid.contains(r##"fill="#000000""##) && solid.contains(r##"stroke="#ff00ff""##), "{solid}");
    let plain = text(&svg(None, TextFill::Solid));
    assert!(plain.contains(r##"fill="#000000""##) && !plain.contains("stroke"), "{plain}");
}

/// A wide outline on small text reaches past the room a turned text is drawn in unless it is made
/// for it: turned a quarter, its outline keeps the size it has upright.
#[test]
fn a_turned_texts_wide_outline_is_not_cut() {
    let bounds = |turn: f64| {
        let mut l = page(Some(5.0), TextFill::None);
        // A square box round the page's centre, so the text in its corner stays on the page turned.
        let e = &mut l.elements[0];
        (e.x, e.y, e.w, e.h) = (20.0, 10.0, 20.0, 20.0);
        if let ElementKind::Text { size, rotation, .. } = &mut e.kind {
            (*size, *rotation) = (2.0, turn);
        }
        let pm = render(&l, &mut [], 288.0, &PageInfo::default()).unwrap();
        let mut found: Option<[u32; 4]> = None;
        for (i, p) in pm.pixels().iter().enumerate() {
            if p.red() > 200 && p.green() < 60 && p.blue() > 200 {
                let (x, y) = (i as u32 % pm.width(), i as u32 / pm.width());
                let [a, b, c, d] = found.unwrap_or([x, y, x, y]);
                found = Some([a.min(x), b.min(y), c.max(x), d.max(y)]);
            }
        }
        found.unwrap()
    };
    let [l, t, r, b] = bounds(0.0);
    let [tl, tt, tr, tb] = bounds(90.0);
    let (across, down) = ((r - l) as i32, (b - t) as i32);
    // Without the room, two pixels of its 23 are cut.
    assert!(((tb - tt) as i32 - across).abs() <= 1 && ((tr - tl) as i32 - down).abs() <= 1, "{l} {t} {r} {b} / {tl} {tt} {tr} {tb}");
}
