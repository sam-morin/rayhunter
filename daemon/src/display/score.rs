//! A hint of how suspicious things look right now, from 0 to 100. The points
//! are judgement calls, not chances that something is wrong.

use std::time::{Duration, Instant};

use rayhunter::analysis::analyzer::EventType;

/// For how long something counts in full
const FULL_FOR: Duration = Duration::from_secs(15 * 60);
/// When it no longer counts at all
const GONE_AFTER: Duration = Duration::from_secs(2 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sign {
    Warning(EventType),
    /// A connection to a tower that looks like a fake one
    Encounter(EventType),
    /// A tower that's not normal at a place we know
    OddTower,
    /// A tower that's hardly known took over with a much stronger signal
    StrongTower,
    Dropout,
}

impl Sign {
    fn points(self) -> u32 {
        match self {
            Sign::Warning(EventType::High) => 70,
            Sign::Warning(EventType::Medium) => 45,
            Sign::Warning(EventType::Low) => 20,
            Sign::Warning(EventType::Informational) => 0,
            Sign::Encounter(EventType::High) => 80,
            Sign::Encounter(_) => 60,
            Sign::OddTower => 25,
            Sign::StrongTower => 15,
            Sign::Dropout => 5,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Sign::Warning(EventType::High) => "high warning",
            Sign::Warning(EventType::Medium) => "med warning",
            Sign::Warning(_) => "low warning",
            Sign::Encounter(_) => "fake tower?",
            Sign::OddTower => "odd tower",
            Sign::StrongTower => "signal jump",
            Sign::Dropout => "dropout",
        }
    }

    /// Only the strongest sign of each kind counts.
    fn is_same_kind(self, other: Sign) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub sign: Sign,
    pub points: u32,
    pub age: Duration,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Score {
    pub total: u32,
    /// Most points first
    pub reasons: Vec<Reason>,
}

impl Score {
    pub fn level(&self) -> &'static str {
        match self.total {
            0..15 => "calm",
            15..40 => "a bit odd",
            40..70 => "suspicious",
            _ => "alarming",
        }
    }
}

#[derive(Default)]
pub struct Signs {
    seen: Vec<(Instant, Sign)>,
}

impl Signs {
    pub fn add(&mut self, sign: Sign, now: Instant) {
        // the same thing again only starts its time over
        self.seen.retain(|(_, other)| *other != sign);
        self.seen.push((now, sign));
    }

    pub fn score(&self, now: Instant) -> Score {
        let mut reasons: Vec<Reason> = vec![];
        for (at, sign) in &self.seen {
            let age = now.duration_since(*at);
            let left = GONE_AFTER.saturating_sub(age).as_secs_f32()
                / (GONE_AFTER - FULL_FOR).as_secs_f32();
            let points = (sign.points() as f32 * left.min(1.0)).round() as u32;
            if points == 0 {
                continue;
            }
            let reason = Reason {
                sign: *sign,
                points,
                age,
            };
            match reasons.iter_mut().find(|r| r.sign.is_same_kind(*sign)) {
                Some(other) if other.points >= points => {}
                Some(other) => *other = reason,
                None => reasons.push(reason),
            }
        }
        // an encounter's points already include what's odd about its tower
        let is_encounter = |reason: &Reason| matches!(reason.sign, Sign::Encounter(_));
        if reasons.iter().any(is_encounter) {
            reasons.retain(|r| !matches!(r.sign, Sign::OddTower | Sign::StrongTower));
        }
        reasons.sort_by_key(|reason| std::cmp::Reverse(reason.points));
        let total = reasons.iter().map(|reason| reason.points).sum::<u32>();
        Score {
            total: total.min(100),
            reasons,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encounter_includes_its_tower() {
        let now = Instant::now();
        let mut signs = Signs::default();
        for sign in [
            Sign::OddTower,
            Sign::StrongTower,
            Sign::Encounter(EventType::Medium),
        ] {
            signs.add(sign, now);
        }
        assert_eq!(signs.score(now).total, 60);
    }

    #[test]
    fn test_score_adds_up_and_fades() {
        let start = Instant::now();
        let mut signs = Signs::default();
        assert_eq!(signs.score(start), Score::default());
        signs.add(Sign::Warning(EventType::Low), start);
        signs.add(Sign::Warning(EventType::High), start);
        signs.add(Sign::OddTower, start);
        signs.add(Sign::OddTower, start);
        let score = signs.score(start + Duration::from_secs(60));
        // each kind counts once
        assert_eq!(score.total, 95);
        assert_eq!(score.reasons.len(), 2);
        assert_eq!(score.level(), "alarming");
        signs.add(Sign::StrongTower, start);
        assert_eq!(signs.score(start).total, 100);

        let later = signs.score(start + Duration::from_secs(80 * 60));
        assert!((20..70).contains(&later.total), "{later:?}");
        assert_eq!(signs.score(start + GONE_AFTER), Score::default());
        // a strong warning that faded doesn't hide a fresh weaker one
        let now = start + GONE_AFTER - Duration::from_secs(60);
        signs.add(Sign::Warning(EventType::Medium), now);
        assert_eq!(
            signs.score(now).reasons[0].sign,
            Sign::Warning(EventType::Medium)
        );
    }
}
