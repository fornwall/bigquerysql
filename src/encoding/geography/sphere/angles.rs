//! Intervals of angles, such as the longitudes of a rectangle or the directions from a point.

use std::f64::consts::{PI, TAU};

/// The angles from `start` up to `end`, in radians from -π to π; if `start` is larger than `end`
/// they pass the angle π. Of the two names of that angle, only `ALL` and `NONE` use -π.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Angles {
    /// The first angle.
    pub start: f64,
    /// The last angle.
    pub end: f64,
}

/// The way from one angle up to another.
fn distance(from: f64, to: f64) -> f64 {
    let distance = to - from;
    if distance >= 0.0 {
        distance
    } else {
        // More accurate for angles near π than adding a turn.
        (to + PI) - (from - PI)
    }
}

/// The name of an angle that intervals use.
fn canonical(angle: f64) -> f64 {
    if angle == -PI { PI } else { angle }
}

/// The angle between -π and π that is a number of turns away from another one.
fn within_a_turn(angle: f64) -> f64 {
    angle - TAU * (angle / TAU).round_ties_even()
}

impl Angles {
    /// Every angle.
    pub const ALL: Angles = Angles {
        start: -PI,
        end: PI,
    };
    /// No angle.
    pub const NONE: Angles = Angles {
        start: PI,
        end: -PI,
    };

    /// The angles from one up to another.
    pub fn new(start: f64, end: f64) -> Angles {
        Angles {
            start: if end == PI { start } else { canonical(start) },
            end: if start == PI { end } else { canonical(end) },
        }
    }

    /// A single angle.
    pub fn only(angle: f64) -> Angles {
        let angle = canonical(angle);
        Angles {
            start: angle,
            end: angle,
        }
    }

    /// The shorter way between two angles.
    #[must_use]
    pub fn between(a: f64, b: f64) -> Angles {
        let [a, b] = [canonical(a), canonical(b)];
        if distance(a, b) <= PI {
            Angles { start: a, end: b }
        } else {
            Angles { start: b, end: a }
        }
    }

    /// The angles from `before` a middle one up to `after` it.
    pub fn around(middle: f64, before: f64, after: f64) -> Angles {
        if before + after + 2.0 * f64::EPSILON >= TAU {
            return Angles::ALL;
        }
        let middle = canonical(middle);
        Angles::new(
            within_a_turn(middle - before),
            within_a_turn(middle + after),
        )
    }

    /// Whether these are all angles.
    pub fn is_all(self) -> bool {
        self.length() >= TAU
    }

    /// Whether there is no angle.
    pub fn is_none(self) -> bool {
        self == Angles::NONE
    }

    /// Whether the interval passes π.
    pub fn passes_pi(self) -> bool {
        self.start > self.end
    }

    /// The way from the first angle to the last, and less than 0 if there is none.
    pub fn length(self) -> f64 {
        let length = self.end - self.start;
        if length >= 0.0 {
            return length;
        }
        let length = length + TAU;
        if length > 0.0 { length } else { -1.0 }
    }

    /// The angle in the middle.
    pub fn middle(self) -> f64 {
        let middle = 0.5 * (self.start + self.end);
        if !self.passes_pi() {
            middle
        } else if middle <= 0.0 {
            middle + PI
        } else {
            middle - PI
        }
    }

    /// Whether an angle is one of these.
    pub fn has(self, angle: f64) -> bool {
        let angle = canonical(angle);
        if self.passes_pi() {
            (angle >= self.start || angle <= self.end) && !self.is_none()
        } else {
            angle >= self.start && angle <= self.end
        }
    }

    /// Whether all angles of another interval are in this one.
    pub fn has_all_of(self, other: Angles) -> bool {
        if self.passes_pi() {
            if other.passes_pi() {
                other.start >= self.start && other.end <= self.end
            } else {
                (other.start >= self.start || other.end <= self.end) && !self.is_none()
            }
        } else if other.passes_pi() {
            self.is_all() || other.is_none()
        } else {
            other.start >= self.start && other.end <= self.end
        }
    }

    /// The angles that are not in this interval, and its ends.
    #[must_use]
    pub fn complement(self) -> Angles {
        if self.start == self.end {
            return Angles::ALL;
        }
        Angles {
            start: self.end,
            end: self.start,
        }
    }

    /// The smallest interval that has both.
    #[must_use]
    pub fn union(self, other: Angles) -> Angles {
        if other.is_none() {
            return self;
        }
        if self.has(other.start) {
            return if !self.has(other.end) {
                Angles {
                    end: other.end,
                    ..self
                }
            } else if self.has_all_of(other) {
                self
            } else {
                Angles::ALL
            };
        }
        if self.has(other.end) {
            return Angles {
                start: other.start,
                ..self
            };
        }
        if self.is_none() || other.has(self.start) {
            return other;
        }
        if distance(other.end, self.start) < distance(self.end, other.start) {
            Angles {
                start: other.start,
                ..self
            }
        } else {
            Angles {
                end: other.end,
                ..self
            }
        }
    }

    /// The common angles; if they are two intervals, the shorter one of the two arguments.
    #[must_use]
    pub fn intersection(self, other: Angles) -> Angles {
        if other.is_none() {
            return other;
        }
        if self.has(other.start) {
            return if !self.has(other.end) {
                Angles {
                    start: other.start,
                    ..self
                }
            } else if other.length() < self.length() {
                other
            } else {
                self
            };
        }
        if self.has(other.end) {
            return Angles {
                end: other.end,
                ..self
            };
        }
        if other.has(self.start) {
            self
        } else {
            Angles::NONE
        }
    }
}
