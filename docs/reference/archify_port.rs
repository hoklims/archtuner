// MIT License
//
// Copyright (c) 2026 tt-a1i (Archify)
// Copyright (c) 2025 Cocoon AI (original "architecture-diagram-generator")
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! Port géométrique de tt-a1i/archify 2.6.0 (MIT), schéma architecture v1.
//! Sources : renderers/architecture/render-architecture.mjs, shared/geometry.mjs
//! et shared/utils.mjs. Le test exemple_deux_modules illustre l’API typée.
//!
//! L’adaptateur appelant valide le JSON, la version, les types, les couleurs
//! et les métadonnées. Ce module autonome ne rend ni SVG ni légende. Les largeurs
//! de texte sont des estimations. Les intersections entre traits ou entre
//! libellés ne sont pas examinées. Les contrôles de taille strictement positive,
//! d’arithmétique finie et des points de passage dans le canevas renforcent
//! ceux du moteur amont. L’ordre des diagnostics suit celui des entrées.

use std::collections::BTreeMap;

pub type Point = [f64; 2];

#[derive(Debug, Clone, Default)]
pub struct Diagram {
    pub view_box: Option<Point>,
    pub components: Vec<Component>,
    pub boundaries: Vec<Boundary>,
    pub connections: Vec<Connection>,
}

#[derive(Debug, Clone)]
pub struct Component {
    pub id: String,
    pub label: String,
    pub pos: Point,
    pub size: Option<Point>,
}

#[derive(Debug, Clone)]
pub struct Boundary {
    pub label: String,
    pub wraps: Vec<String>,
    pub pad: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default)]
pub enum Route {
    #[default]
    Auto,
    Straight,
    OrthogonalH,
    OrthogonalV,
}

#[derive(Debug, Clone, Default)]
pub struct Connection {
    pub from: String,
    pub to: String,
    pub label: String,
    pub from_side: Option<Side>,
    pub to_side: Option<Side>,
    pub route: Route,
    /// Some(vec![]) impose une ligne droite, y compris si route vaut Auto.
    pub via: Option<Vec<Point>>,
    pub label_at: Option<Point>,
    pub label_dx: f64,
    pub label_dy: f64,
    pub label_segment: Option<usize>,
    pub width: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, PartialEq)]
pub struct Layout {
    pub view_box: Point,
    /// Ordre identique à Diagram.boundaries.
    pub boundaries: Vec<Rect>,
}

#[derive(Debug, PartialEq)]
pub struct Issue {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

fn report(errors: &mut Vec<Issue>, code: &'static str, path: &str, message: impl Into<String>) {
    errors.push(Issue {
        code,
        path: path.into(),
        message: message.into(),
    });
}

fn finite([x, y]: Point) -> bool {
    x.is_finite() && y.is_finite()
}

fn text_units(label: &str) -> usize {
    label
        .chars()
        .map(|c| match c as u32 {
            0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f000..=0x1faff
            | 0x20000..=0x3fffd => 2,
            _ => 1,
        })
        .sum()
}

impl Rect {
    fn right(self) -> f64 {
        self.x + self.width
    }
    fn bottom(self) -> f64 {
        self.y + self.height
    }
    fn center(self) -> Point {
        [self.x + self.width / 2., self.y + self.height / 2.]
    }
    fn valid(self) -> bool {
        finite([self.x, self.y])
            && finite([self.width, self.height])
            && self.width > 0.
            && self.height > 0.
            && finite([self.right(), self.bottom()])
    }
    fn fits(self, [w, h]: Point) -> bool {
        self.x >= 0. && self.y >= 0. && self.right() <= w && self.bottom() <= h
    }
    pub fn overlaps(self, b: Self, gap: f64) -> bool {
        self.right() + gap > b.x
            && b.right() + gap > self.x
            && self.bottom() + gap > b.y
            && b.bottom() + gap > self.y
    }
    fn anchor(self, side: Side) -> Point {
        let [cx, cy] = self.center();
        match side {
            Side::Left => [self.x, cy],
            Side::Right => [self.right(), cy],
            Side::Top => [cx, self.y],
            Side::Bottom => [cx, self.bottom()],
        }
    }
}

fn envelope(
    b: &Boundary,
    rects: &BTreeMap<&str, Rect>,
    path: &str,
    errors: &mut Vec<Issue>,
) -> Option<Rect> {
    let count = errors.len();
    let pad = b.pad.unwrap_or(30.);
    if pad < 0. || !pad.is_finite() {
        report(
            errors,
            "invalid_pad",
            &format!("{path}/pad"),
            "Marge négative ou non finie",
        );
    }
    if b.wraps.is_empty() || b.label.is_empty() {
        report(
            errors,
            "empty_boundary",
            path,
            "Libellé et liste de membres requis",
        );
    }
    let (mut l, mut t, mut r, mut d) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for (j, id) in b.wraps.iter().enumerate() {
        if let Some(c) = rects.get(id.as_str()) {
            l = l.min(c.x);
            t = t.min(c.y);
            r = r.max(c.right());
            d = d.max(c.bottom());
        } else {
            report(
                errors,
                "unknown_wrap",
                &format!("{path}/wraps/{j}"),
                format!("Membre inconnu « {id} »"),
            );
        }
    }
    if count != errors.len() {
        return None;
    }
    // Archify réserve toujours 20 px sous les membres, même avec pad = 0.
    let rect = Rect {
        x: l - pad,
        y: t - pad,
        width: r - l + 2. * pad,
        height: d - t + pad + 20.,
    };
    if !rect.valid() {
        report(
            errors,
            "invalid_envelope",
            path,
            "Dimensions calculées hors plage",
        );
        return None;
    }
    Some(rect)
}

fn anchors(e: &Connection, a: Rect, b: Rect) -> (Point, Point) {
    use Side::*;
    let ([x, y], [u, v]) = (a.center(), b.center());
    let sides = if u < x {
        (Left, Right)
    } else if u > x {
        (Right, Left)
    } else if v > y {
        (Bottom, Top)
    } else {
        (Top, Bottom)
    };
    (
        a.anchor(e.from_side.unwrap_or(sides.0)),
        b.anchor(e.to_side.unwrap_or(sides.1)),
    )
}

fn label_position(e: &Connection, a: Point, b: Point) -> Point {
    if let Some(p) = e.label_at {
        return p;
    }
    let mid = |x: f64, y: f64| x / 2. + y / 2.;
    let (x, y) = (mid(a[0], b[0]), mid(a[1], b[1]));
    let elbows = match e.route {
        Route::Auto if (a[0] - b[0]).abs() < 4. || (a[1] - b[1]).abs() < 4. => None,
        Route::Auto | Route::OrthogonalH => Some([[x, a[1]], [x, b[1]]]),
        Route::OrthogonalV => Some([[a[0], y], [b[0], y]]),
        Route::Straight => None,
    };
    let via = e
        .via
        .as_deref()
        .unwrap_or_else(|| elbows.as_ref().map_or(&[][..], |p| &p[..]));
    let [lx, ly] = if via.is_empty() {
        [x, a[1]]
    } else {
        let i = e.label_segment.unwrap_or(1).min(via.len());
        let p = if i == 0 { a } else { via[i - 1] };
        let q = via.get(i).copied().unwrap_or(b);
        [mid(p[0], q[0]), mid(p[1], q[1])]
    };
    [lx + e.label_dx, ly - 10. + e.label_dy]
}

fn check_edge(
    e: &Connection,
    rects: &BTreeMap<&str, Rect>,
    view: Point,
    path: &str,
    errors: &mut Vec<Issue>,
) {
    for (field, id) in [("from", &e.from), ("to", &e.to)] {
        if !rects.contains_key(id.as_str()) {
            report(
                errors,
                "unknown_endpoint",
                &format!("{path}/{field}"),
                format!("Extrémité inconnue « {id} »"),
            );
        }
    }
    for (j, &[x, y]) in e.via.as_deref().unwrap_or_default().iter().enumerate() {
        if !finite([x, y]) || x < 0. || y < 0. || x > view[0] || y > view[1] {
            report(
                errors,
                "invalid_waypoint",
                &format!("{path}/via/{j}"),
                "Point non fini ou hors canevas",
            );
        }
    }
    if !finite([e.label_dx, e.label_dy])
        || e.label_at.is_some_and(|p| !finite(p))
        || e.width.is_some_and(|w| !w.is_finite() || w < 0.5)
    {
        report(
            errors,
            "invalid_edge",
            path,
            "Largeur ou position du libellé invalide",
        );
    }
    let (Some(&from), Some(&to)) = (rects.get(e.from.as_str()), rects.get(e.to.as_str())) else {
        return;
    };
    let (a, b) = anchors(e, from, to);
    let distance = (a[0] - b[0]).hypot(a[1] - b[1]);
    if !distance.is_finite() || distance < 24. {
        report(
            errors,
            "invalid_span",
            path,
            "Distance entre ancrages non finie ou inférieure à 24 px",
        );
    }
    if e.label.is_empty() {
        return;
    }
    let [x, y] = label_position(e, a, b);
    let width = (text_units(&e.label) as f64 * 4.8 + 10.).max(30.);
    let label = Rect {
        x: x - width / 2.,
        y: y - 10.,
        width,
        height: 14.,
    };
    if !label.valid() {
        report(errors, "invalid_label", path, "Position calculée non finie");
    } else {
        for (id, r) in rects {
            if label.overlaps(*r, -2.) {
                report(
                    errors,
                    "label_collision",
                    path,
                    format!("Libellé sur le composant « {id} »"),
                );
            }
        }
    }
}

/// Validation pure de la géométrie. Les erreurs fondamentales d'identité ou
/// de coordonnées interrompent la phase avant les calculs qui en dépendent.
pub fn validate(d: &Diagram) -> Result<Layout, Vec<Issue>> {
    let mut errors = Vec::new();
    if d.components.is_empty() {
        report(
            &mut errors,
            "empty_components",
            "/components",
            "Au moins un composant requis",
        );
    }
    if d.view_box
        .is_some_and(|v| !finite(v) || v[0] < 320. || v[1] < 240.)
    {
        report(
            &mut errors,
            "invalid_view",
            "/meta/viewBox",
            "Dimensions finies de 320 × 240 minimum",
        );
    }
    let mut ids = BTreeMap::new();
    let mut boxes = Vec::new();
    for (i, c) in d.components.iter().enumerate() {
        let path = format!("/components/{i}");
        let mut bytes = c.id.bytes();
        if !bytes.next().is_some_and(|v| v.is_ascii_alphabetic())
            || !bytes.all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_'))
        {
            report(
                &mut errors,
                "invalid_id",
                &format!("{path}/id"),
                "Identifiant Archify invalide",
            );
        }
        let [x, y] = c.pos;
        let [width, height] = c.size.unwrap_or([120., 60.]);
        let r = Rect {
            x,
            y,
            width,
            height,
        };
        if !r.valid() {
            report(
                &mut errors,
                "invalid_rect",
                &path,
                "Position ou dimensions invalides",
            );
        }
        if ids.insert(c.id.as_str(), r).is_some() {
            report(
                &mut errors,
                "duplicate_id",
                &format!("{path}/id"),
                format!("Doublon « {} »", c.id),
            );
        }
        if c.label.is_empty() || text_units(&c.label) as f64 * 6.6 > width + 8. {
            report(
                &mut errors,
                "invalid_title",
                &format!("{path}/label"),
                "Libellé vide ou trop large",
            );
        }
        boxes.push(r);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut boundaries = Vec::new();
    for (i, b) in d.boundaries.iter().enumerate() {
        if let Some(r) = envelope(b, &ids, &format!("/boundaries/{i}"), &mut errors) {
            boundaries.push(r);
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let view_box = d.view_box.unwrap_or_else(|| {
        let [w, h] = boxes
            .iter()
            .chain(&boundaries)
            .fold([0_f64; 2], |[w, h], r| {
                [w.max(r.right()), h.max(r.bottom())]
            });
        [(w + 40.).ceil(), (h + 40. + 28.).ceil()]
    });
    for (i, a) in boxes.iter().enumerate() {
        let path = format!("/components/{i}");
        if !a.fits(view_box) {
            report(
                &mut errors,
                "outside_component",
                &path,
                "Composant hors canevas",
            );
        }
        for (j, b) in boxes.iter().enumerate().skip(i + 1) {
            if a.overlaps(*b, 8.) {
                report(
                    &mut errors,
                    "component_collision",
                    &path,
                    format!("Écart inférieur à 8 px avec « {} »", d.components[j].id),
                );
            }
        }
    }
    for (i, r) in boundaries.iter().enumerate() {
        if !r.fits(view_box) {
            report(
                &mut errors,
                "outside_boundary",
                &format!("/boundaries/{i}"),
                "Enveloppe hors canevas",
            );
        }
    }
    for (i, e) in d.connections.iter().enumerate() {
        check_edge(e, &ids, view_box, &format!("/connections/{i}"), &mut errors);
    }
    if errors.is_empty() {
        Ok(Layout {
            view_box,
            boundaries,
        })
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> Diagram {
        let node = |id: &str, x| Component {
            id: id.into(),
            label: id.into(),
            pos: [x, 50.],
            size: None,
        };
        Diagram {
            view_box: None,
            components: vec![node("api", 40.), node("db", 240.)],
            boundaries: vec![Boundary {
                label: "Local".into(),
                wraps: vec!["api".into(), "db".into()],
                pad: None,
            }],
            connections: vec![Connection {
                from: "api".into(),
                to: "db".into(),
                label: "SQL".into(),
                ..Connection::default()
            }],
        }
    }

    fn rejects(code: &str, change: impl FnOnce(&mut Diagram)) {
        let mut d = pair();
        change(&mut d);
        let issues = validate(&d).unwrap_err();
        assert!(issues.iter().any(|e| e.code == code), "{issues:?}");
    }

    #[test]
    fn exemple_deux_modules() {
        let layout = validate(&pair()).unwrap();
        assert_eq!(layout.view_box, [430., 198.]);
        assert_eq!(
            layout.boundaries,
            [Rect {
                x: 10.,
                y: 20.,
                width: 380.,
                height: 110.
            }]
        );
    }
    #[test]
    fn enveloppe_partielle_et_marge_nulle() {
        let mut d = pair();
        d.boundaries[0].wraps.remove(0);
        d.boundaries[0].pad = Some(0.);
        assert_eq!(
            validate(&d).unwrap().boundaries[0],
            Rect {
                x: 240.,
                y: 50.,
                width: 120.,
                height: 80.
            }
        );
    }
    #[test]
    fn ecart_minimal_inclusif() {
        let mut d = pair();
        d.connections.clear();
        d.components[1].pos[0] = 168.;
        validate(&d).unwrap();
        rejects("component_collision", |d| d.components[1].pos[0] = 167.9);
        rejects("component_collision", |d| d.components[1].pos[0] = 40.);
    }
    #[test]
    fn limites_du_canevas() {
        let mut d = pair();
        d.view_box = Some([390., 240.]);
        validate(&d).unwrap();
        rejects("invalid_view", |d| d.view_box = Some([319., 240.]));
        rejects("outside_boundary", |d| d.view_box = Some([389., 240.]));
        rejects("outside_component", |d| d.view_box = Some([359., 240.]));
        rejects("outside_component", |d| d.components[0].pos[1] = -1.);
        rejects("outside_boundary", |d| d.components[0].pos[1] = 29.);
    }
    #[test]
    fn identites_et_references() {
        rejects("empty_components", |d| d.components.clear());
        rejects("invalid_id", |d| d.components[1].id = "1abc".into());
        rejects("duplicate_id", |d| d.components[1].id = "api".into());
        rejects("unknown_endpoint", |d| d.connections[0].to = "404".into());
        rejects("unknown_endpoint", |d| {
            d.connections[0].from = "autre".into()
        });
        rejects("unknown_wrap", |d| {
            d.boundaries[0].wraps.push("autre".into())
        });
        rejects("empty_boundary", |d| d.boundaries[0].wraps.clear());
    }
    #[test]
    fn flottants_et_debordements() {
        rejects("invalid_rect", |d| d.components[0].pos[0] = f64::NAN);
        rejects("invalid_rect", |d| {
            d.components[0].size = Some([f64::INFINITY, 60.])
        });
        rejects("invalid_rect", |d| d.components[0].size = Some([120., 0.]));
        rejects("invalid_rect", |d| {
            d.components[0].pos[0] = f64::MAX;
            d.components[0].size = Some([f64::MAX, 60.]);
        });
        rejects("invalid_pad", |d| d.boundaries[0].pad = Some(-1.));
        rejects("invalid_envelope", |d| d.boundaries[0].pad = Some(f64::MAX));
        rejects("invalid_view", |d| d.view_box = Some([800., f64::NAN]));
        rejects("invalid_waypoint", |d| {
            d.connections[0].via = Some(vec![[5., f64::NEG_INFINITY]])
        });
        rejects("invalid_waypoint", |d| {
            d.connections[0].via = Some(vec![[431., 10.]])
        });
        rejects("invalid_edge", |d| {
            d.connections[0].label_at = Some([f64::NAN, 1.])
        });
        rejects("invalid_edge", |d| d.connections[0].width = Some(0.1));
    }
    #[test]
    fn distance_entre_ancrages_sans_detour() {
        let mut d = pair();
        d.components[1].pos[0] = 184.;
        d.connections[0].label.clear();
        validate(&d).unwrap();
        rejects("invalid_span", |d| {
            d.components[1].pos[0] = 183.;
            d.connections[0].via = Some(vec![[170., 180.]]);
        });
    }
    #[test]
    fn collisions_et_texte_large() {
        rejects("label_collision", |d| {
            d.connections[0].label_at = Some([65., 80.])
        });
        rejects("label_collision", |d| d.connections[0].label_dx = 90.);
        rejects("invalid_title", |d| d.components[0].label = "設".repeat(10));
    }
    #[test]
    fn passage_explicite_et_etiquette() {
        let mut d = pair();
        let e = &mut d.connections[0];
        e.from_side = Some(Side::Bottom);
        e.to_side = Some(Side::Bottom);
        e.via = Some(vec![[100., 165.], [300., 165.]]);
        assert_eq!(label_position(e, [100., 110.], [300., 110.]), [200., 155.]);
        validate(&d).unwrap();
    }
}
