//! What the person draws over the picture to show what they mean. Marks never become part of the
//! document: they go along with one request, and the panel takes them away after it.

use serde_json::{Value, json};

use crate::document::Document;

/// Most marks one request carries.
pub const MAX_MARKS: usize = 40;
/// A line whose ends meet, as a share of its size, goes around something.
const CLOSED: f64 = 0.35;

/// The colors to draw with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Red,
    Blue,
    Green,
}

impl Ink {
    /// As the models are told.
    pub fn name(self) -> &'static str {
        match self {
            Ink::Red => "red",
            Ink::Blue => "blue",
            Ink::Green => "green",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Ink::Red => [230, 30, 40],
            Ink::Blue => [20, 90, 235],
            Ink::Green => [0, 150, 60],
        }
    }
}

/// One line, in document pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    pub ink: Ink,
    pub points: Vec<[f64; 2]>,
}

impl Mark {
    /// Left, top, width and height; nothing without points.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let first = self.points.first()?;
        let (mut low, mut high) = (*first, *first);
        for p in &self.points {
            for k in 0..2 {
                (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k]));
            }
        }
        Some([low[0], low[1], high[0] - low[0], high[1] - low[1]])
    }

    /// Whether it goes around something, like a hand-drawn circle.
    pub fn is_loop(&self) -> bool {
        let (Some([_, _, w, h]), [first, .., last]) = (self.bounds(), &self.points[..]) else { return false };
        let size = w.hypot(h);
        // A line drawn back and forth ends where it began too, but holds nothing.
        self.points.len() > 4 && size > 0.0 && w.min(h) > 0.1 * w.max(h) && (first[0] - last[0]).hypot(first[1] - last[1]) < CLOSED * size
    }
}

/// Every mark in percent of the canvas, for the chat model.
pub(crate) fn describe(marks: &[Mark], doc: &Document) -> Value {
    let at = |p: &[f64; 2]| doc.percent([p[0], p[1], 0.0, 0.0]).as_array().and_then(|v| v.get(..2)).map(<[Value]>::to_vec);
    let rows = marks.iter().filter_map(|m| {
        let bounds = m.bounds()?;
        Some(if m.is_loop() {
            json!({"color": m.ink.name(), "around": doc.percent(bounds)})
        } else {
            json!({"color": m.ink.name(), "line_from": m.points.first().and_then(at), "to": m.points.last().and_then(at), "region": doc.percent(bounds)})
        })
    });
    Value::Array(rows.collect())
}

/// `marks` after what they were drawn over went from `was` to `now` (left, top, width, height).
pub(crate) fn moved(marks: &[Mark], was: [f64; 4], now: [f64; 4]) -> Vec<Mark> {
    let along = |v: f64, k: usize| now[k] + (v - was[k]) * if was[k + 2] > 0.0 { now[k + 2] / was[k + 2] } else { 1.0 };
    marks.iter().map(|m| Mark { ink: m.ink, points: m.points.iter().map(|p| [along(p[0], 0), along(p[1], 1)]).collect() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[[f64; 2]]) -> Mark {
        Mark { ink: Ink::Red, points: points.to_vec() }
    }

    #[test]
    fn a_sloppy_circle_goes_around_something_and_a_line_or_scribble_does_not() {
        let round =
            |turn: f64| line(&(0..=20).map(|i| (f64::from(i) / 20.0 * turn).sin_cos()).map(|(s, c)| [100.0 + 50.0 * c, 80.0 + 40.0 * s]).collect::<Vec<_>>());
        assert!(round(6.3).is_loop() && round(5.7).is_loop(), "closed, or nearly");
        assert!(!round(3.0).is_loop(), "half a circle is an arc");
        assert!(!line(&[[0.0, 0.0], [50.0, 10.0], [100.0, 0.0], [150.0, 5.0], [200.0, 0.0]]).is_loop());
        assert!(!line(&[[0.0, 0.0], [90.0, 1.0], [0.0, 2.0], [90.0, 3.0], [0.0, 4.0]]).is_loop(), "back and forth");
        assert!(!line(&[[5.0, 5.0]]).is_loop());
    }

    #[test]
    fn marks_follow_what_they_were_drawn_over() {
        let was = [10.0, 10.0, 100.0, 50.0];
        let same = moved(&[line(&[[10.0, 10.0], [110.0, 60.0]])], was, [0.0, 20.0, 200.0, 100.0]);
        assert_eq!(same[0].points, [[0.0, 20.0], [200.0, 120.0]]);
    }
}
