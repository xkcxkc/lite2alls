using System;
using System.Drawing;
using System.Collections.Generic;

namespace Lite2alls.Core
{
    public sealed class GestureMatch
    {
        public GestureRule Rule;
        public string Sign;
        public double BestScore = 10, SecondScore = 10, Threshold;
    }

    public static class DtwRecognizer
    {
        private const int N = 48;

        private static double Dist(PointF p, PointF q)
        {
            double x = p.X - q.X, y = p.Y - q.Y;
            return Math.Sqrt(x * x + y * y);
        }

        private sealed class Shape
        {
            public readonly PointF[] P = new PointF[N], T = new PointF[N];
            public readonly double Straightness, Aspect;
            public readonly bool Valid;

            public Shape(IList<PointF> p)
            {
                if (p == null || p.Count < 2) return;
                int n = p.Count;
                double x0 = p[0].X, x1 = x0, y0 = p[0].Y, y1 = y0, length = 0;
                for (int i = 1; i < n; i++)
                {
                    x0 = Math.Min(x0, p[i].X);
                    y0 = Math.Min(y0, p[i].Y);
                    x1 = Math.Max(x1, p[i].X);
                    y1 = Math.Max(y1, p[i].Y);
                    length += Dist(p[i - 1], p[i]);
                }
                double w = x1 - x0, h = y1 - y0, L = Math.Max(w, h);
                if (!(L > 0) || double.IsInfinity(length) || double.IsNaN(length)) return;
                L = Math.Max(1, L);
                Straightness = Dist(p[0], p[n - 1]) / Math.Max(1, length);
                Aspect = Math.Min(w, h) / L;
                double sx = Math.Max(w, 0.20 * L), sy = Math.Max(h, 0.20 * L);
                if (Straightness > 0.80 || Aspect < 0.12) sx = sy = L;

                PointF[] q = new PointF[n];
                double[] arc = new double[n];
                for (int i = 1; i < n; i++)
                {
                    q[i] = new PointF((float)((p[i].X - p[0].X) / sx), (float)((p[i].Y - p[0].Y) / sy));
                    arc[i] = arc[i - 1] + Dist(q[i - 1], q[i]);
                }
                double cx = 0, cy = 0;
                int k = 1;
                for (int i = 0; i < N; i++)
                {
                    double t = arc[n - 1] * i / 47.0;
                    while (k < n - 1 && arc[k] < t) k++;
                    float f = (float)((t - arc[k - 1]) / Math.Max(0.000001, arc[k] - arc[k - 1]));
                    PointF a = q[k - 1], b = q[k];
                    P[i] = new PointF(a.X + f * (b.X - a.X), a.Y + f * (b.Y - a.Y));
                    cx += P[i].X;
                    cy += P[i].Y;
                }
                for (int i = 0; i < N; i++)
                    P[i] = new PointF(P[i].X - (float)(cx / N), P[i].Y - (float)(cy / N));
                for (int i = 0; i < N; i++)
                {
                    PointF a = P[Math.Max(0, i - 2)], b = P[Math.Min(N - 1, i + 2)];
                    float d = (float)Math.Max(0.00001, Dist(a, b));
                    T[i] = new PointF((float)((b.X - a.X) / d), (float)((b.Y - a.Y) / d));
                }
                Valid = true;
            }

            public double Score(Shape model)
            {
                if (!Valid || !model.Valid) return 10;
                bool linear = model.Straightness > 0.97;
                if (linear && Straightness < 0.73) return 10;
                if (!linear && ((Straightness > 0.87 && model.Straightness < 0.80) ||
                    (Aspect < 0.12 && model.Aspect >= 0.20))) return 10;

                double[] prev = new double[N + 1], row = new double[N + 1];
                for (int j = 1; j <= N; j++) prev[j] = 100;
                for (int i = 1; i <= N; i++)
                {
                    int lo = Math.Max(1, i - 9), hi = Math.Min(N, i + 9);
                    row[lo - 1] = 100;
                    if (hi < N) row[hi + 1] = 100;
                    for (int j = lo; j <= hi; j++)
                    {
                        PointF a = T[i - 1], b = model.T[j - 1];
                        double angle = 1 - Math.Min(1, a.X * b.X + a.Y * b.Y);
                        double cost = Dist(P[i - 1], model.P[j - 1]) + 0.19 * angle;
                        row[j] = cost + Math.Min(prev[j - 1], Math.Min(prev[j], row[j - 1]) + 0.035);
                    }
                    double[] swap = prev;
                    prev = row;
                    row = swap;
                }
                double e = Dist(P[0], model.P[0]) + Dist(P[47], model.P[47]);
                double h = Dist(T[1], model.T[1]) + Dist(T[46], model.T[46]);
                return prev[N] / 48.0 + 0.16 * e + 0.074 * h;
            }
        }

        public static PointF[] Points(double[] data)
        {
            PointF[] result = new PointF[data.Length / 2];
            for (int i = 0; i < result.Length; i++)
                result[i] = new PointF((float)data[2 * i], (float)data[2 * i + 1]);
            return result;
        }

        public static GestureRule Match(Point[] points, string app, GestureSettings settings)
        {
            return MatchDetailed(points, app, settings).Rule;
        }

        public static GestureMatch MatchDetailed(Point[] points, string app, GestureSettings settings)
        {
            return MatchDetailed(points == null ? null : Array.ConvertAll(points, p => (PointF)p), app, settings);
        }

        public static GestureRule Match(IList<PointF> points, string app, GestureSettings settings)
        {
            return MatchDetailed(points, app, settings).Rule;
        }

        public static GestureMatch MatchDetailed(IList<PointF> points, string app, GestureSettings settings)
        {
            GestureMatch result = new GestureMatch { Threshold = 0.14 + settings.Sensitive * 0.0016 };
            Shape input = new Shape(points);
            if (!input.Valid) return result;
            GestureRule winner = null;
            foreach (GestureTemplate template in settings.Templates)
            {
                if (template == null || !template.IsValid()) continue;
                GestureRule rule = settings.Rules.Find(r => r.Sign == template.Sign &&
                    string.Equals(app, r.App, StringComparison.OrdinalIgnoreCase)) ??
                    settings.Rules.Find(r => r.Sign == template.Sign && r.App == "*");
                if (rule == null) continue;
                double score = input.Score(new Shape(Points(template.Data)));
                if (score < result.BestScore)
                {
                    result.SecondScore = result.BestScore;
                    result.BestScore = score;
                    result.Sign = template.Sign;
                    winner = rule;
                }
                else if (score < result.SecondScore) result.SecondScore = score;
            }
            if (result.Sign != null && result.BestScore <= result.Threshold &&
                result.SecondScore - result.BestScore >= 0.024) result.Rule = winner;
            return result;
        }
    }
}
