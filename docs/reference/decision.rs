//! Référence numérique 1.0, sans dépendance. Coûts en minutes.
//! Ce fichier ne contient ni serveur MCP, ni accès au dépôt, ni exécuteur.
#![forbid(unsafe_code)]
const B: i128 = 10_000;
pub type Result<T> = std::result::Result<T, &'static str>;
fn mul(x: i128, y: i128) -> Result<i128> {
    x.checked_mul(y).ok_or("NUMERIC_OVERFLOW")
}
fn add(x: i128, y: i128) -> Result<i128> {
    x.checked_add(y).ok_or("NUMERIC_OVERFLOW")
}
#[derive(Debug, PartialEq, Eq)]
pub struct Fraction {
    pub num: i128,
    pub den: i128,
}
impl Fraction {
    pub fn at_least(&self, minutes: i64) -> Result<bool> {
        Ok(self.num >= mul(self.den, minutes as i128)?)
    }
    pub fn milli_floor(&self) -> Result<i128> {
        Ok(mul(self.num, 1000)?.div_euclid(self.den))
    }
}
/// Les bornes du score sont les numérateurs N du paragraphe 05.
#[derive(Debug, PartialEq, Eq)]
pub struct Score {
    pub low: i128,
    pub high: i128,
    pub coverage_bp: i128,
}
pub struct Metric {
    pub weight: u16,
    pub good: i64,
    pub bad: i64,
    pub actual: Option<i64>,
}
pub fn score(xs: &[Metric]) -> Result<Score> {
    let (mut low, mut high, mut coverage_bp, mut total) = (0, 0, 0, 0);
    for x in xs {
        let w = i128::from(x.weight);
        total = add(total, w)?;
        let d = i128::from(x.bad) - i128::from(x.good);
        if d == 0 || total > B {
            return Err("INVALID_POLICY");
        }
        if let Some(m) = x.actual {
            let n = ((i128::from(m) - i128::from(x.good)) * d.signum()).clamp(0, d.abs());
            let loss = (n * B + d.abs() - 1) / d.abs();
            low += w * loss;
            high += w * loss;
            coverage_bp += w;
        } else {
            high += w * B
        }
    }
    if total != B {
        return Err("INVALID_POLICY");
    }
    Ok(Score {
        low,
        high,
        coverage_bp,
    })
}
pub struct Scenario {
    pub mass_bp: u16,
    pub base: i64,
    pub future: i64,
    pub migration: i64,
    pub risk: i64,
}
/// Agrégation exacte avant arrondi, y compris si la queue coupe une masse.
pub fn value(xs: &[Scenario], cut: u16, lambda: u16, tail: u16) -> Result<Fraction> {
    let (a, l, q) = (i128::from(cut), i128::from(lambda), i128::from(tail));
    if a > B || l > B || q == 0 || q > B || (a > 0 && l > 0) {
        return Err("INVALID_POLICY");
    }
    let mut rows = Vec::new();
    let (mut mass, mut p) = (0, 0);
    for x in xs {
        let w = i128::from(x.mass_bp);
        mass = add(mass, w)?;
        if mass > B
            || w == 0
            || [x.base, x.future, x.migration, x.risk]
                .iter()
                .any(|&v| v < 0)
        {
            return Err("INVALID_SCENARIO");
        }
        let d = i128::from(x.base) - i128::from(x.future);
        let g = mul(B, d - i128::from(x.migration) - i128::from(x.risk))? - mul(a, d.max(0))?;
        p = add(p, mul(w, g)?)?;
        rows.push((g, w));
    }
    if mass != B {
        return Err("INVALID_SCENARIO");
    }
    rows.sort_by_key(|r| r.0);
    let (mut rem, mut tail_sum) = (q, 0);
    for (g, w) in rows {
        let u = rem.min(w);
        tail_sum = add(tail_sum, mul(u, g)?)?;
        rem -= u;
        if rem == 0 {
            break;
        }
    }
    Ok(Fraction {
        num: add(mul((B - l) * q, p)?, mul(l * B, tail_sum)?)?,
        den: B * B * B * q,
    })
}
#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub r: u8,
    pub t: u8,
    pub budget: u16,
    pub previous: bool,
    pub ticket: bool,
    pub freeze: bool,
    pub unique: bool,
}
#[derive(Debug)]
pub struct Plan {
    pub r: u8,
    pub t: u8,
    pub cost: i64,
    pub drift: u16,
    pub gain: Fraction,
}
#[derive(Debug)]
pub struct Decision {
    pub before: u16,
    pub count: u16,
    pub best: Option<Plan>,
    pub event: &'static str,
}
fn drift(minutes: i64) -> Result<u16> {
    let n = score(&[Metric {
        weight: 10000,
        good: 0,
        bad: 2400,
        actual: Some(minutes),
    }])?
    .low;
    u16::try_from(n / B).map_err(|_| "NUMERIC_OVERFLOW")
}
/// Profil remises/TVA de référence. Les scores du code sont en points de base.
pub fn solve(s: Case) -> Result<Decision> {
    if s.r > 10 || s.t > 10 || (s.ticket && s.r == 0) {
        return Err("INVALID_SCENARIO");
    }
    let base = 120 * i64::from(s.r + s.t);
    let before = drift(base)?;
    let sustained = before >= 5000 && s.previous;
    let mut count = 0u16;
    let mut best: Option<Plan> = None;
    let masks = [0u8, 3, 5, 6, 7];
    for r in masks {
        for t in masks {
            if (s.freeze && (r | t) & 4 != 0)
                || (s.unique && t != 7)
                || (!s.unique && !sustained && s.ticket && t != 0)
            {
                continue;
            }
            let mut cost = 0i64;
            let mut future = 0i64;
            for (m, f) in [(r, s.r), (t, s.t)] {
                let n = i64::from(m.count_ones());
                let y = i64::from(m != 0);
                cost += 180 * y + 120 * n;
                future += 60 * i64::from(f) * (2 - n + y);
            }
            if cost > i64::from(s.budget) {
                continue;
            }
            count += 1;
            let gain = value(
                &[Scenario {
                    mass_bp: 10000,
                    base,
                    future,
                    migration: cost,
                    risk: 0,
                }],
                2500,
                0,
                10000,
            )?;
            let candidate = Plan {
                r,
                t,
                cost,
                drift: drift(future)?,
                gain,
            };
            let key = |a: &Plan| {
                (
                    -a.gain.num,
                    a.cost,
                    u8::from(a.r != 0) + u8::from(a.t != 0),
                    a.r,
                    a.t,
                )
            };
            if best.as_ref().is_none_or(|p| key(&candidate) < key(p)) {
                best = Some(candidate)
            }
        }
    }
    let event = match &best {
        None => "policy.conflict",
        Some(_) if s.unique => "compliance.review",
        Some(_) if !(sustained || s.ticket) => "observe",
        Some(p) if p.gain.at_least(120)? => "refactor.propose",
        _ => "refactor.defer",
    };
    Ok(Decision {
        before,
        count,
        best,
        event,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn default_case() -> Case {
        Case {
            r: 10,
            t: 2,
            budget: 720,
            previous: true,
            ticket: false,
            freeze: false,
            unique: false,
        }
    }
    #[test]
    fn published_cases() {
        let c = default_case();
        for (s, n, r, t, v, d, event) in [
            (c, 9, 7, 0, 360, 1000, "refactor.propose"),
            (
                Case { r: 2, t: 10, ..c },
                9,
                0,
                7,
                360,
                1000,
                "refactor.propose",
            ),
            (
                Case { budget: 360, ..c },
                1,
                0,
                0,
                0,
                6000,
                "refactor.defer",
            ),
            (
                Case { budget: 480, ..c },
                7,
                3,
                0,
                30,
                3500,
                "refactor.defer",
            ),
            (
                Case {
                    r: 8,
                    t: 0,
                    budget: 540,
                    ticket: true,
                    ..c
                },
                5,
                7,
                0,
                180,
                0,
                "refactor.propose",
            ),
            (
                Case {
                    r: 3,
                    t: 2,
                    unique: true,
                    ..c
                },
                1,
                0,
                7,
                -360,
                1500,
                "compliance.review",
            ),
            (
                Case { r: 8, t: 8, ..c },
                9,
                0,
                7,
                180,
                4000,
                "refactor.propose",
            ),
            (
                Case {
                    r: 10,
                    t: 10,
                    budget: 1080,
                    ..c
                },
                25,
                7,
                7,
                720,
                0,
                "refactor.propose",
            ),
            (
                Case {
                    previous: false,
                    ..c
                },
                9,
                7,
                0,
                360,
                1000,
                "observe",
            ),
        ] {
            let out = solve(s).unwrap();
            let p = out.best.unwrap();
            assert_eq!(
                (
                    out.count,
                    p.r,
                    p.t,
                    p.gain.milli_floor().unwrap(),
                    p.drift,
                    out.event
                ),
                (n, r, t, v * 1000, d, event)
            )
        }
    }
    #[test]
    fn conflict() {
        let d = solve(Case {
            r: 3,
            unique: true,
            freeze: true,
            ..default_case()
        })
        .unwrap();
        assert!(d.best.is_none());
        assert_eq!((d.count, d.before, d.event), (0, 2500, "policy.conflict"))
    }
    #[test]
    fn partial_score() {
        let got = score(&[
            Metric {
                weight: 6000,
                good: 100,
                bad: 0,
                actual: Some(50),
            },
            Metric {
                weight: 4000,
                good: 0,
                bad: 10,
                actual: None,
            },
        ])
        .unwrap();
        assert_eq!(
            got,
            Score {
                low: 30_000_000,
                high: 70_000_000,
                coverage_bp: 6000
            }
        )
    }
    #[test]
    fn rounding_and_saturation() {
        for (m, loss) in [(1, 3334), (-1, 0), (7, 10000)] {
            assert_eq!(
                score(&[Metric {
                    weight: 10000,
                    good: 0,
                    bad: 3,
                    actual: Some(m)
                }])
                .unwrap()
                .low,
                loss * B
            )
        }
    }
    #[test]
    fn invalid_inputs() {
        assert!(score(&[]).is_err());
        assert!(
            score(&[Metric {
                weight: 10000,
                good: 0,
                bad: 0,
                actual: Some(0)
            }])
            .is_err()
        );
        assert!(value(&[], 1, 1, 1).is_err());
        assert!(value(&[], 0, 0, 0).is_err());
        assert!(value(&[scenario(9999, 100)], 0, 0, 1).is_err());
        assert!(
            solve(Case {
                r: 0,
                ticket: true,
                ..default_case()
            })
            .is_err()
        )
    }
    fn scenario(mass_bp: u16, delta: i64) -> Scenario {
        Scenario {
            mass_bp,
            base: delta.max(0),
            future: (-delta).max(0),
            migration: 0,
            risk: 0,
        }
    }
    #[test]
    fn risk_tail() {
        let s = [scenario(5000, 600), scenario(5000, -240)];
        assert_eq!(
            value(&s, 0, 5000, 5000).unwrap().milli_floor().unwrap(),
            -30000
        );
        assert_eq!(
            value(&s, 0, 0, 5000).unwrap().milli_floor().unwrap(),
            180000
        )
    }
    #[test]
    fn fractional_tail() {
        let s = [scenario(7500, 120), scenario(2500, -60)];
        assert_eq!(
            value(&s, 0, 10000, 5000).unwrap().milli_floor().unwrap(),
            30000
        )
    }
    #[test]
    fn haircut_never_reduces_loss() {
        let s = [scenario(10000, -10)];
        assert_eq!(
            value(&s, 2500, 0, 10000).unwrap().milli_floor().unwrap(),
            -10000
        )
    }
    #[test]
    fn inclusive_minimum() {
        let f = value(&[scenario(10000, 160)], 2500, 0, 10000).unwrap();
        assert!(f.at_least(120).unwrap());
        assert!(!f.at_least(121).unwrap())
    }
    #[test]
    fn numeric_error() {
        assert_eq!(mul(i128::MAX, 2), Err("NUMERIC_OVERFLOW"))
    }
    #[test]
    fn domain_sweep() {
        let c = default_case();
        let mut cases = 0;
        for r in 0..=10 {
            for t in 0..=10 {
                for h in 0..=18 {
                    for b in 0..16 {
                        let s = Case {
                            r,
                            t,
                            budget: 60 * h,
                            previous: b & 1 != 0,
                            ticket: b & 2 != 0,
                            freeze: b & 4 != 0,
                            unique: b & 8 != 0,
                        };
                        if s.ticket && r == 0 {
                            continue;
                        }
                        let d = solve(s).unwrap();
                        cases += 1;
                        assert_eq!(d.before, 500 * u16::from(r + t));
                        assert_eq!(d.best.is_none(), s.unique && (s.freeze || h < 9));
                        if let Some(p) = d.best {
                            assert!(p.cost <= i64::from(s.budget) && p.drift <= d.before);
                            if d.event == "refactor.propose" {
                                assert!(p.gain.at_least(120).unwrap() && !s.unique)
                            }
                            if s.unique {
                                assert_eq!(p.t, 7)
                            }
                            if s.freeze {
                                assert_eq!((p.r | p.t) & 4, 0)
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 35112);
        assert_eq!(solve(c).unwrap().count, 9)
    }
}
