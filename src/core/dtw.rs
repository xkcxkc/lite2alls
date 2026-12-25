use super::models::{GestureRule, GestureSettings};

pub type Point = (f32, f32);
const N: usize = 48;

#[derive(Debug)]
pub struct GestureMatch<'a> {
    pub rule: Option<&'a GestureRule>,
    pub sign: Option<&'a str>,
    pub best_score: f64,
    pub second_score: f64,
    pub threshold: f64,
}

fn distance(a: Point, b: Point) -> f64 {
    let dx = f64::from(a.0 - b.0);
    let dy = f64::from(a.1 - b.1);
    (dx * dx + dy * dy).sqrt()
}

struct Shape {
    positions: [Point; N],
    tangents: [Point; N],
    straightness: f64,
    aspect: f64,
}

impl Shape {
    fn new(points: &[Point]) -> Option<Self> {
        if points.len() < 2 {
            return None;
        }
        let first = points[0];
        let (mut x0, mut y0) = first;
        let (mut x1, mut y1) = first;
        let mut length = 0.;
        for pair in points.windows(2) {
            let (x, y) = pair[1];
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            length += distance(pair[0], pair[1]);
        }
        let w = f64::from(x1) - f64::from(x0);
        let h = f64::from(y1) - f64::from(y0);
        if w.max(h) <= 0. || !length.is_finite() {
            return None;
        }
        let extent = w.max(h).max(1.);
        let straightness = distance(first, *points.last()?) / length.max(1.);
        let aspect = w.min(h) / extent;

        // 近似直线保持原长宽比，避免将微小抖动拉伸成折线。
        let (sx, sy) = if straightness > 0.8 || aspect < 0.12 {
            (extent, extent)
        } else {
            (w.max(0.2 * extent), h.max(0.2 * extent))
        };
        let normalized = points
            .iter()
            .map(|&(x, y)| {
                (
                    (f64::from(x - first.0) / sx) as f32,
                    (f64::from(y - first.1) / sy) as f32,
                )
            })
            .collect::<Vec<_>>();
        let mut arc = vec![0.; points.len()];
        for i in 1..points.len() {
            arc[i] = arc[i - 1] + distance(normalized[i - 1], normalized[i]);
        }

        // 以弧长等距采样，位置和切线与原版 PointF 一样采用单精度。
        let mut positions = [(0., 0.); N];
        let mut cx = 0.;
        let mut cy = 0.;
        let mut k = 1;
        for (i, p) in positions.iter_mut().enumerate() {
            let t = arc[arc.len() - 1] * i as f64 / (N - 1) as f64;
            while k < arc.len() - 1 && arc[k] < t {
                k += 1;
            }
            let f = ((t - arc[k - 1]) / (arc[k] - arc[k - 1]).max(1e-6)) as f32;
            let a = normalized[k - 1];
            let b = normalized[k];
            *p = (a.0 + f * (b.0 - a.0), a.1 + f * (b.1 - a.1));
            cx += f64::from(p.0);
            cy += f64::from(p.1);
        }
        for p in &mut positions {
            p.0 -= (cx / N as f64) as f32;
            p.1 -= (cy / N as f64) as f32;
        }
        let tangents = std::array::from_fn(|i| {
            let a = positions[i.saturating_sub(2)];
            let b = positions[(i + 2).min(N - 1)];
            let d = distance(a, b).max(1e-5) as f32;
            ((b.0 - a.0) / d, (b.1 - a.1) / d)
        });
        Some(Self {
            positions,
            tangents,
            straightness,
            aspect,
        })
    }

    fn score(&self, model: &Self) -> f64 {
        let linear = model.straightness > 0.97;
        if linear && self.straightness < 0.73
            || !linear
                && ((self.straightness > 0.87 && model.straightness < 0.80)
                    || (self.aspect < 0.12 && model.aspect >= 0.20))
        {
            return 10.;
        }
        let mut prev = [100f64; N + 1];
        let mut row = [100f64; N + 1];
        prev[0] = 0.;
        for i in 1..=N {
            // 只计算对角线两侧九个采样点以内的路径，覆盖滚动数组的边界。
            let lo = i.saturating_sub(9).max(1);
            let hi = (i + 9).min(N);
            row[lo - 1] = 100.;
            if hi < N {
                row[hi + 1] = 100.;
            }
            for j in lo..=hi {
                let a = self.tangents[i - 1];
                let b = model.tangents[j - 1];
                let angle = 1. - (a.0 * b.0 + a.1 * b.1).min(1.);
                let cost = distance(self.positions[i - 1], model.positions[j - 1])
                    + 0.19 * f64::from(angle);
                row[j] = cost + prev[j - 1].min(prev[j].min(row[j - 1]) + 0.035);
            }
            std::mem::swap(&mut row, &mut prev);
        }
        let e = distance(self.positions[0], model.positions[0])
            + distance(self.positions[N - 1], model.positions[N - 1]);
        let h = distance(self.tangents[1], model.tangents[1])
            + distance(self.tangents[N - 2], model.tangents[N - 2]);
        prev[N] / N as f64 + 0.16 * e + 0.074 * h
    }
}

pub fn points(data: &[f64]) -> Vec<Point> {
    data.chunks_exact(2)
        .map(|p| (p[0] as f32, p[1] as f32))
        .collect()
}

pub fn match_detailed<'a>(
    stroke: &[Point],
    app: &str,
    settings: &'a GestureSettings,
) -> GestureMatch<'a> {
    let mut result = GestureMatch {
        rule: None,
        sign: None,
        best_score: 10.,
        second_score: 10.,
        threshold: 0.14 + f64::from(settings.sensitive) * 0.0016,
    };
    let Some(input) = Shape::new(stroke) else {
        return result;
    };
    let mut winner = None;
    let app = app.to_uppercase();
    for template in &settings.templates {
        if !template.is_valid() {
            continue;
        }
        let rule = settings
            .rules
            .iter()
            .find(|r| r.sign == template.sign && r.app.to_uppercase() == app)
            .or_else(|| {
                settings
                    .rules
                    .iter()
                    .find(|r| r.sign == template.sign && r.app == "*")
            });
        let Some(rule) = rule else {
            continue;
        };
        let Some(model) = Shape::new(&points(&template.data)) else {
            continue;
        };
        let score = input.score(&model);
        if score < result.best_score {
            result.second_score = result.best_score;
            result.best_score = score;
            result.sign = Some(&template.sign);
            winner = Some(rule);
        } else if score < result.second_score {
            result.second_score = score;
        }
    }
    if result.best_score <= result.threshold && result.second_score - result.best_score >= 0.024 {
        result.rule = winner;
    }
    result
}

pub fn match_rule<'a>(
    stroke: &[Point],
    app: &str,
    settings: &'a GestureSettings,
) -> Option<&'a GestureRule> {
    match_detailed(stroke, app, settings).rule
}

pub struct DtwRecognizer;
impl DtwRecognizer {
    pub fn points(data: &[f64]) -> Vec<Point> {
        points(data)
    }
    pub fn match_rule<'a>(
        stroke: &[Point],
        app: &str,
        settings: &'a GestureSettings,
    ) -> Option<&'a GestureRule> {
        match_rule(stroke, app, settings)
    }
    pub fn match_detailed<'a>(
        stroke: &[Point],
        app: &str,
        settings: &'a GestureSettings,
    ) -> GestureMatch<'a> {
        match_detailed(stroke, app, settings)
    }
    pub fn match_detailed_i32<'a>(
        stroke: &[(i32, i32)],
        app: &str,
        settings: &'a GestureSettings,
    ) -> GestureMatch<'a> {
        let stroke: Vec<_> = stroke.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
        match_detailed(&stroke, app, settings)
    }
    pub fn match_rule_i32<'a>(
        stroke: &[(i32, i32)],
        app: &str,
        settings: &'a GestureSettings,
    ) -> Option<&'a GestureRule> {
        Self::match_detailed_i32(stroke, app, settings).rule
    }
}
