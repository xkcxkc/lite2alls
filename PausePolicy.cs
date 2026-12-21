using System;
using System.Collections.Generic;
using System.Drawing;
using System.Linq;

static class PausePolicy {
 public static string Normalize(string raw){
  var s=(raw??"").Trim().Trim('"').Replace('/','\\');
  s=s.Substring(s.LastIndexOf('\\')+1).Trim();
  if(s.Length==0 || s.IndexOfAny("<>:\"|?*".ToCharArray())>=0 || s.Any(Char.IsControl) ||
     s.EndsWith(".") || s.Equals(".exe",StringComparison.OrdinalIgnoreCase))
   throw new ArgumentException("请输入程序名，例如 GeekDesk.exe。");
  return s.EndsWith(".exe",StringComparison.OrdinalIgnoreCase)?s:s+".exe";
 }
 public static string[] Names(IEnumerable<string> items,bool legacy){
  var source=items??Enumerable.Empty<string>();
  if(legacy)source=source.Concat(new[]{"GeekDesk.exe"});
  return source.Where(x=>!String.IsNullOrWhiteSpace(x)).Select(Normalize)
    .Distinct(StringComparer.OrdinalIgnoreCase).OrderBy(x=>x,StringComparer.OrdinalIgnoreCase).ToArray();
 }
 public static bool FullScreen(Rectangle client,Rectangle display,bool shell,bool zoomedWithFrame){
  if(shell||zoomedWithFrame||client.Width<=0||client.Height<=0||display.Width<=0||display.Height<=0)return false;
  return client.Left<=display.Left+1 && client.Top<=display.Top+1 &&
   client.Right>=display.Right-1 && client.Bottom>=display.Bottom-1;
 }
 public static string Reason(bool manual,string app,string[] names,bool ignoreFull,bool full){
  if(manual)return "已手动暂停";
  if(String.IsNullOrEmpty(app))return "自动暂停 · 无法识别窗口";
  if(names.Contains(app,StringComparer.OrdinalIgnoreCase))return "自动暂停 · "+app;
  if(ignoreFull && full)return "自动暂停 · 全屏";
  return "";
 }
 public static bool CanCapture(string reason,int foregroundPid,int pointerPid,bool control,uint age){
  return reason=="" && foregroundPid>0 && foregroundPid==pointerPid && !control && age<600;
 }
}

// Owned by the hook thread. Never retain an unbounded trail if a release is lost.
sealed class StrokeBuffer {
 public readonly List<Point> Points=new List<Point>(256);
 public bool Drawing {get{return Points.Count>1;}}
 public void Append(Point p,int threshold){
  Point a=Points[Points.Count-1];if(p==a)return;
  double dx=(double)p.X-a.X,dy=(double)p.Y-a.Y;
  if(!Drawing && dx*dx+dy*dy<(double)threshold*threshold)return;
  if(Points.Count>=2048){
   for(int i=1;i<1024;i++)Points[i]=Points[2*i];
   Points.RemoveRange(1024,Points.Count-1024);
  }
  Points.Add(p);
 }
}
