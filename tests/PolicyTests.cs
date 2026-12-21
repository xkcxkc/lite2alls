using System;
using System.Drawing;
using System.Linq;
class PolicyTests {
 static int count;
 static void Check(bool ok,string scenario){
  if(!ok)throw new Exception(scenario);
  count++;
 }
 static void Main(){
  var names=PausePolicy.Names(new[]{@"D:\Apps\Photoshop.exe","photoshop"," GeEkDesK "},true);
  Check(names.Length==2,"case-insensitive deduplication");
  Check(PausePolicy.Names(new[]{"Photoshop.exe"},true).Contains("GeekDesk.exe"),"upgrade");
  Check(PausePolicy.Names(new string[0],false).Length==0,"explicit removal");
  foreach(string invalid in new[]{"*.exe",".exe","", "C:\\", "a?b.exe"}){
   bool rejected=false;try{PausePolicy.Normalize(invalid);}catch(ArgumentException){rejected=true;}
   Check(rejected,invalid);
  }
  var secondary=new Rectangle(-2560,-180,2560,1440);
  Check(PausePolicy.FullScreen(secondary,secondary,false,false),"borderless secondary monitor");
  Check(!PausePolicy.FullScreen(secondary,secondary,true,false),"desktop");
  Check(!PausePolicy.FullScreen(secondary,secondary,false,true),"ordinary maximized");
  Check(!PausePolicy.FullScreen(new Rectangle(-2560,-180,2560,1400),secondary,false,false),"work area");
  Check(!PausePolicy.FullScreen(Rectangle.Empty,secondary,false,false),"minimized");
  Func<string,bool,string> reason=(app,full)=>PausePolicy.Reason(false,app,names,true,full);
  Check(reason("GEEKDESK.exe",false)!="","GeekDesk foreground");
  Check(reason("Photoshop.exe",false)!="","Photoshop foreground");
  Check(reason("game.exe",true)!="","fullscreen game");
  Check(reason("game.exe",false)=="","leave fullscreen");
  Check(PausePolicy.Reason(false,"game.exe",names,false,true)=="","disable fullscreen rule");
  Check(PausePolicy.Reason(true,"game.exe",names,true,false)!="","manual pause sticky");
  Check(reason(null,false)!="","unresolved process");
  Check(!PausePolicy.CanCapture("",17,42,false,0),"GeekDesk under pointer before activation");
  Check(!PausePolicy.CanCapture(reason("GeekDesk.exe",false),42,42,false,0),"no synthetic GeekDesk click");
  Check(!PausePolicy.CanCapture("",17,17,true,0),"tray and menus");
  Check(!PausePolicy.CanCapture("",17,17,false,600),"UI stale");
  Check(PausePolicy.CanCapture("",17,17,false,100),"active window");
  var stroke=new StrokeBuffer();stroke.Points.Add(Point.Empty);stroke.Append(new Point(2,2),5);
  Check(!stroke.Drawing,"click jitter");stroke.Append(new Point(3,4),5);
  Check(stroke.Drawing,"threshold");
  for(int i=0;i<50000;i++)stroke.Append(new Point(i,2),5);
  Check(stroke.Points.Count<=2048 && stroke.Points.First()==Point.Empty && stroke.Points.Last().X==49999,"bounded path");
  Console.WriteLine("PASS "+count+" policy and stroke checks");
 }
}
