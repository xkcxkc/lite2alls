using System;
using System.IO;
using System.Linq;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Diagnostics;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Microsoft.Win32;

static class LoginStart {
 const string Key=@"Software\Microsoft\Windows\CurrentVersion\Run", Name="RightInk";
 static string Command { get { return "\""+Application.ExecutablePath+"\" --background"; } }
 public static bool Registered(){
  using(var key=Registry.CurrentUser.OpenSubKey(Key))
   return key!=null && String.Equals(key.GetValue(Name) as string,Command,StringComparison.OrdinalIgnoreCase);
 }
 public static bool DisabledByWindows(){
  using(var key=Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run")){
   var state=key==null?null:key.GetValue(Name) as byte[];
   return state!=null && state.Length>0 && (state[0]==3 || state[0]==7);
  }
 }
 // A separate, explicit choice is required before moving a shared shortcut.
 public static void OfferMigration(){
  string path=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonStartup),"MouseInc.exe.lnk");
  if(!File.Exists(path))return;
  try{
   using(var approved=Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder")){
    var state=approved==null?null:approved.GetValue(Path.GetFileName(path)) as byte[];
    if(state!=null && state.Length>0 && (state[0]==3 || state[0]==7))return;
   }
   dynamic shell=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell",true));
   dynamic shortcut=shell.CreateShortcut(path);
   string target=shortcut.TargetPath;
   if(!String.Equals(Path.GetFileName(target),"MouseInc.exe",StringComparison.OrdinalIgnoreCase))
    throw new IOException("快捷方式目标不匹配，未移动。");
   string dir=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"RightInk","Backup");
   string message="RightInk 已启用开机自启。是否同时关闭 MouseInc 自启？\n\n"+target+
    "\n\n这会将所有用户共用的启动快捷方式移至以下目录，保留程序及配置。\n"+dir;
   if(MessageBox.Show(message,"RightInk",MessageBoxButtons.YesNo,MessageBoxIcon.Question)!=DialogResult.Yes)return;
   Directory.CreateDirectory(dir);
   File.Move(path,Path.Combine(dir,"MouseInc-"+DateTime.Now.ToString("yyyyMMdd-HHmmss")+".lnk"));
   if(File.Exists(path))throw new IOException("快捷方式仍在启动目录中。");
  }catch(Exception ex){
   MessageBox.Show("RightInk 已启用开机自启。请在任务管理器的“启动”页禁用 MouseInc。\n"+ex.Message,
    "RightInk",MessageBoxButtons.OK,MessageBoxIcon.Warning);
  }
 }
 public static void Set(bool enable){
  if(enable){
   if(Command.Length>260)throw new IOException("程序路径过长，请将 RightInk 移到更短的路径后重试。");
   using(var key=Registry.CurrentUser.CreateSubKey(Key))
    key.SetValue(Name,Command,RegistryValueKind.String);
  }else if(Registered()){
   using(var key=Registry.CurrentUser.OpenSubKey(Key,true))
    if(key!=null)key.DeleteValue(Name,false);
  }
  if(Registered()!=enable)throw new IOException("启动项未保存。");
 }
}
class Rule {public string App,Sign,Name,Action;}
class Template {public string Sign; public int[] Data;}
class Config {
 public string[] Exclude; public bool IgnoreFullScreen;
 public int StartDistance,Timeout,Sensitive,Width,FontSize,Offset;
 public string Color,FailColor; public Rule[] Rules; public Template[] Templates;
}
// Two independent per-pixel-alpha surfaces. Never use a transparency key:
// it cannot represent partially covered pixels on text and stroke edges.
sealed class Layer:NativeWindow,IDisposable {
 const string G="gdi32.dll",U="user32.dll";
 [StructLayout(LayoutKind.Sequential)] struct Header {
  public int size,width,height; public short planes,bits;
  public int compression,imageSize,x,y,used,important;
 }
 [DllImport(G)] static extern IntPtr CreateCompatibleDC(IntPtr h);
 [DllImport(G)] static extern bool DeleteDC(IntPtr h);
 [DllImport(G)] static extern bool DeleteObject(IntPtr h);
 [DllImport(G)] static extern IntPtr SelectObject(IntPtr dc,IntPtr obj);
 [DllImport(G)] static extern IntPtr CreateDIBSection(IntPtr dc,ref Header info,int usage,out IntPtr bits,IntPtr section,int offset);
 [DllImport(U,SetLastError=true)] static extern bool UpdateLayeredWindow(IntPtr hwnd,IntPtr dst,ref Point pos,ref Size size,IntPtr src,ref Point origin,int key,ref uint blend,int flags);
 [DllImport(U)] static extern bool ShowWindow(IntPtr h,int command);
 IntPtr dc,dib,old;
 Bitmap image;
 bool shown;
 public Layer(){
  CreateHandle(new CreateParams{Style=unchecked((int)0x80000000),ExStyle=0x080800A8});
 }
 void Release(){
  if(image!=null){image.Dispose();image=null;}
  if(old!=IntPtr.Zero)SelectObject(dc,old);
  if(dib!=IntPtr.Zero)DeleteObject(dib);
  if(dc!=IntPtr.Zero)DeleteDC(dc);
  dc=dib=old=IntPtr.Zero;
 }
 public void HideLayer(){if(shown)ShowWindow(Handle,0);shown=false;Release();}
 public void Dispose(){HideLayer();DestroyHandle();}
 public void PaintFrame(Rectangle rect,Action<Graphics> draw,bool verify){
  int w=rect.Width,h=rect.Height;
  if(w<=0||h<=0||(long)w*h>32000000){HideLayer();return;}
  if(image==null||image.Width<w||image.Height<h){
   Release();
   int bw=(w+127)&~127,bh=(h+63)&~63;
   dc=CreateCompatibleDC(IntPtr.Zero);IntPtr ptr;
   var info=new Header{size=40,width=bw,height=-bh,planes=1,bits=32};
   dib=CreateDIBSection(dc,ref info,0,out ptr,IntPtr.Zero,0);
   if(dc==IntPtr.Zero||dib==IntPtr.Zero)throw new InvalidOperationException("创建透明画布失败");
   old=SelectObject(dc,dib);
   image=new Bitmap(bw,bh,bw*4,System.Drawing.Imaging.PixelFormat.Format32bppPArgb,ptr);
  }
  using(var g=Graphics.FromImage(image)){
   g.Clear(Color.Transparent);
   g.SmoothingMode=SmoothingMode.AntiAlias;
   g.PixelOffsetMode=PixelOffsetMode.HighQuality;
   g.TextRenderingHint=System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
   g.TranslateTransform(-rect.X,-rect.Y);
   draw(g);
  }
  Point pos=rect.Location,origin=Point.Empty;Size size=rect.Size;uint blend=0x01FF0000;
  if(verify){
   int partialCount=0,opaque=0;
   for(int y=0;y<h;y++)for(int x=0;x<w;x++){
    var px=image.GetPixel(x,y);
    if(px.A>0&&px.A<255)partialCount++;
    if(px.A==255)opaque++;
    if(px.A>0&&px.R==0&&px.G==0&&px.B==0)throw new Exception("black fill");
   }
   if(partialCount==0||opaque==0||image.GetPixel(0,0).A!=0)throw new Exception("alpha");
   Console.WriteLine("alpha edges "+partialCount+" opaque "+opaque);
   pos=new Point(-30000,-30000);
  }
  if(!UpdateLayeredWindow(Handle,IntPtr.Zero,ref pos,ref size,dc,ref origin,0,ref blend,2))
   throw new System.ComponentModel.Win32Exception();
  if(!shown){ShowWindow(Handle,4);shown=true;}
 }
}
class Ink:Form {
 const string U="user32.dll";
 delegate IntPtr Callback(int n,IntPtr w,IntPtr l);
 [DllImport(U,SetLastError=true)] static extern IntPtr SetWindowsHookEx(int id,Callback cb,IntPtr mod,uint thread);
 [DllImport("kernel32.dll")] static extern IntPtr GetModuleHandle(string name);
 [DllImport(U)] static extern bool UnhookWindowsHookEx(IntPtr h);
 [DllImport(U)] static extern IntPtr CallNextHookEx(IntPtr h,int n,IntPtr w,IntPtr l);
 [DllImport(U)] static extern IntPtr GetForegroundWindow();
 [DllImport(U)] static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
 [DllImport(U)] static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport(U)] static extern bool PostMessage(IntPtr h,int msg,IntPtr wp,IntPtr lp);
 [DllImport(U)] static extern void mouse_event(int flags,int x,int y,int data,UIntPtr extra);
 [DllImport(U)] static extern void keybd_event(byte vk,byte scan,int flags,UIntPtr extra);
 [DllImport(U)] static extern short GetAsyncKeyState(int key);
 [DllImport(U)] static extern bool SetProcessDPIAware();
 struct Rect {public int x,y,r,b;}
 static string file=Path.Combine(Application.StartupPath,"RightInk.json");
 Config c; Dictionary<string,Shape> shapes;
 static double Dist(PointF a,PointF b){double x=a.X-b.X,y=a.Y-b.Y;return Math.Sqrt(x*x+y*y);}
 // Uniform, direction-sensitive recognition. Normalize the axes before
 // arc-length resampling so a wide stroke retains its corners.
 sealed class Shape {
  const int N=48;
  public PointF[] points=new PointF[N], tangent=new PointF[N];
  public double aspect,straightness;
  public Shape(Point[] raw){
   double w=raw.Max(q=>q.X)-raw.Min(q=>q.X),h=raw.Max(q=>q.Y)-raw.Min(q=>q.Y);
   double longest=Math.Max(1,Math.Max(w,h));
   aspect=Math.Min(w,h)/longest;
   double sx=Math.Max(w,.20*longest),sy=Math.Max(h,.20*longest);
   // Preserve direction of nearly straight strokes.
   double length=0;
   for(int i=1;i<raw.Length;i++)length+=Dist(raw[i],raw[i-1]);
   straightness=Dist(raw[0],raw.Last())/Math.Max(1,length);
   if(straightness>.80||aspect<.12)sx=sy=longest;
   var p=new PointF[raw.Length];var d=new double[p.Length];
   for(int i=0;i<p.Length;i++){
    p[i]=new PointF((float)((raw[i].X-raw[0].X)/sx),(float)((raw[i].Y-raw[0].Y)/sy));
    if(i>0)d[i]=d[i-1]+Dist(p[i],p[i-1]);
   }
   int k=1;
   for(int i=0;i<N;i++){
    double t=d.Last()*i/(N-1);
    while(k<p.Length-1&&d[k]<t)k++;
    float f=(float)((t-d[k-1])/Math.Max(.000001,d[k]-d[k-1]));
    points[i]=new PointF(p[k-1].X+f*(p[k].X-p[k-1].X),p[k-1].Y+f*(p[k].Y-p[k-1].Y));
   }
   float cx=points.Average(q=>q.X),cy=points.Average(q=>q.Y);
   for(int i=0;i<N;i++){points[i].X-=cx;points[i].Y-=cy;}
   for(int i=0;i<N;i++){
    var a=points[Math.Max(0,i-2)];var b=points[Math.Min(N-1,i+2)];
    float len=(float)Math.Max(.00001,Dist(a,b));
    tangent[i]=new PointF((b.X-a.X)/len,(b.Y-a.Y)/len);
   }
  }
  public double Score(Shape model){
   // Banded dynamic time warping. A small penalty discourages skipping turns.
   bool linear=model.straightness>.97;
   if(linear&&straightness<.73)return 10;
   if(!linear&&((straightness>.87&&model.straightness<.80)||(aspect<.12&&model.aspect>=.20)))return 10;
   var prev=new double[N+1];var row=new double[N+1];
   for(int j=1;j<=N;j++)prev[j]=100;
   for(int i=1;i<=N;i++){
    int lo=Math.Max(1,i-9),hi=Math.Min(N,i+9);
    row[lo-1]=100;if(hi<N)row[hi+1]=100;
    for(int j=lo;j<=hi;j++){
     var a=tangent[i-1];var b=model.tangent[j-1];
     double angle=1-Math.Min(1,a.X*b.X+a.Y*b.Y);
     double cost=Dist(points[i-1],model.points[j-1])+.19*angle;
     row[j]=cost+Math.Min(prev[j-1],.035+Math.Min(row[j-1],prev[j]));
    }
    var tmp=row;row=prev;prev=tmp;
   }
   double ends=Dist(points[0],model.points[0])+Dist(points[N-1],model.points[N-1]);
   double heading=Dist(tangent[1],model.tangent[1])+Dist(tangent[N-2],model.tangent[N-2]);
   return prev[N]/N+.16*ends+.074*heading;
  }
 }
 static Point[] Points(Template t){return Enumerable.Range(0,t.Data.Length/2).Select(i=>new Point(t.Data[2*i],t.Data[2*i+1])).ToArray();}
 // Only publish a fully parsed configuration. Never overwrite a concurrent edit.
 string loadedText;
 void LoadConfig(){
  string text=File.ReadAllText(file);
  var a=new JavaScriptSerializer().Deserialize<Config>(text);
  shapes=ValidateConfig(a);c=a;loadedText=text;
 }
 static Dictionary<string,Shape> ValidateConfig(Config a){
  if(a.Templates.Any(t=>t.Data==null||t.Data.Length<4||t.Data.Length%2!=0))
   throw new Exception("手势轨迹数据不完整");
  var map=a.Templates.ToDictionary(t=>t.Sign,t=>new Shape(Points(t)));
  if(a.StartDistance<1||a.Timeout<10||a.Sensitive<0||a.Sensitive>100||a.Width<1||a.Width>40||a.FontSize<1||a.FontSize>150||a.Exclude==null)throw new Exception("参数超出范围");
  ColorTranslator.FromHtml(a.Color);ColorTranslator.FromHtml(a.FailColor);
  foreach(var r in a.Rules){
   if(!map.ContainsKey(r.Sign)||String.IsNullOrEmpty(r.App)||String.IsNullOrEmpty(r.Name))throw new Exception("请检查规则");
   if(r.Action!="Settings"&&r.Action!="274 40022")KeysFor(r.Action);
  }
  return map;
 }
 void Commit(Config next,string expected){
  var map=ValidateConfig(next);
  string text=new JavaScriptSerializer().Serialize(next);
  string tmp=file+"."+Guid.NewGuid().ToString("N")+".tmp";
  try{
   File.WriteAllText(tmp,text,new System.Text.UTF8Encoding(false));
   if(expected!=loadedText||File.ReadAllText(file)!=expected)
    throw new Exception("配置已被其他程序修改，请关闭编辑器再打开。");
   File.Replace(tmp,file,file+".bak");
  }finally{if(File.Exists(tmp))File.Delete(tmp);}
  shapes=map;c=next;loadedText=text;
 }
 static bool Applies(Rule r,string name){return r.App=="*"||String.Equals(r.App,name,StringComparison.OrdinalIgnoreCase);}
 Rule Match(Point[] p,string app){
  if(p.Length<2)return null;
  var v=new Shape(p);double best=10,second=10;string sign=null;
  foreach(var pair in shapes){
   if(!c.Rules.Any(r=>r.Sign==pair.Key&&Applies(r,app)))continue;
   double score=v.Score(pair.Value);
   if(score<best){second=best;best=score;sign=pair.Key;}
   else if(score<second)second=score;
  }
  if(sign==null||best>.14+c.Sensitive*.0016||second-best<.024)return null;
  return c.Rules.FirstOrDefault(r=>r.Sign==sign&&String.Equals(r.App,app,StringComparison.OrdinalIgnoreCase))??
   c.Rules.FirstOrDefault(r=>r.Sign==sign&&r.App=="*");
 }
 static byte[] KeysFor(string s){
  return s.ToUpperInvariant().Split('+').Select(k=>{
   switch(k.Trim()){
    case "CTRL":return (byte)17;case "SHIFT":return (byte)16;case "ALT":return (byte)18;case "ESC":return (byte)27;
    default:return checked((byte)(Keys)Enum.Parse(typeof(Keys),k.Trim(),true));
   }
  }).ToArray();
 }
 Editor editor;
 void Settings(){
  if(editor==null||editor.IsDisposed)editor=new Editor(this);
  if(!editor.Visible)editor.Show();
  editor.WindowState=FormWindowState.Normal;editor.BringToFront();editor.Activate();
 }
 sealed class HotBox:TextBox {
  public HotBox(){ReadOnly=true;ShortcutsEnabled=false;BackColor=Color.White;Cursor=Cursors.Hand;}
  public static string FormatKey(Keys key){
   var k=key&Keys.KeyCode;
   if(k==Keys.ControlKey||k==Keys.ShiftKey||k==Keys.Menu||k==Keys.LWin||k==Keys.RWin||k==Keys.None)return null;
   var s=new List<string>();
   if((key&Keys.Control)!=0)s.Add("Ctrl");
   if((key&Keys.Alt)!=0)s.Add("Alt");
   if((key&Keys.Shift)!=0)s.Add("Shift");
   s.Add(k==Keys.Escape?"Esc":k.ToString());
   return String.Join("+",s);
  }
  protected override bool ProcessCmdKey(ref Message m,Keys key){
   if(key==Keys.Tab||key==(Keys.Tab|Keys.Shift))return base.ProcessCmdKey(ref m,key);
   string chord=FormatKey(key);
   if(chord!=null){Text=chord;SelectAll();}
   return true;
  }
  protected override void OnKeyDown(KeyEventArgs e){
   string chord=FormatKey(e.KeyData);if(chord!=null){Text=chord;SelectAll();}e.SuppressKeyPress=true;
  }
 }
 sealed class Pad:Panel {
  public List<Point> raw=new List<Point>(); public bool recording;
  public Action Finished;
  public Pad(){DoubleBuffered=true;Cursor=Cursors.Cross;BackColor=Color.FromArgb(248,249,251);}
  protected override void OnMouseDown(MouseEventArgs e){
   if(e.Button!=MouseButtons.Left&&e.Button!=MouseButtons.Right)return;
   Capture=true;recording=true;raw.Clear();raw.Add(e.Location);Invalidate();
  }
  protected override void OnMouseMove(MouseEventArgs e){
   if(!recording)return;
   var p=new Point(Math.Min(Width-1,Math.Max(0,e.X)),Math.Min(Height-1,Math.Max(0,e.Y)));
   if(Dist(p,raw.Last())>=2){raw.Add(p);Invalidate();}
  }
  protected override void OnMouseUp(MouseEventArgs e){
   if(!recording)return;
   OnMouseMove(e);recording=false;Capture=false;Finished();Invalidate();
  }
  protected override void OnMouseCaptureChanged(EventArgs e){
   if(recording&&!Capture){recording=false;raw.Clear();Finished();Invalidate();}
  }
  public static List<Point> Fit(IEnumerable<Point> data,Rectangle rect){
   var p=data.ToArray();if(p.Length<2)return new List<Point>();
   int left=p.Min(q=>q.X),top=p.Min(q=>q.Y),w=p.Max(q=>q.X)-left,h=p.Max(q=>q.Y)-top;
   double scale=Math.Min(rect.Width/(double)Math.Max(1,w),rect.Height/(double)Math.Max(1,h));
   return p.Select(q=>new Point((int)Math.Round(rect.Left+rect.Width*.5+(q.X-left-w*.5)*scale),
    (int)Math.Round(rect.Top+rect.Height*.5+(q.Y-top-h*.5)*scale))).ToList();
  }
  protected override void OnPaint(PaintEventArgs e){
   var g=e.Graphics;g.SmoothingMode=SmoothingMode.AntiAlias;
   using(var brush=new SolidBrush(Color.FromArgb(215,221,228)))
    for(int i=Width/2%20;i<Width;i+=20)for(int j=Height/2%20;j<Height;j+=20)g.FillEllipse(brush,i,j,1.7f,1.7f);
   if(raw.Count>=2){
    Stroke(g,raw,Editor.orange,3);
    using(var b=new SolidBrush(Editor.orange))g.FillEllipse(b,raw[0].X-4,raw[0].Y-4,8,8);
   }else if(!recording)TextRenderer.DrawText(g,"按住左键或右键，在这里画一个手势",Font,ClientRectangle,Editor.muted,TextFormatFlags.HorizontalCenter|TextFormatFlags.VerticalCenter);
   using(var pen=new Pen(Editor.edge))g.DrawRectangle(pen,0,0,Width-1,Height-1);
  }
 }
 sealed class Editor:Form {
  public static readonly Color orange=Color.FromArgb(228,106,51),muted=Color.FromArgb(92,103,120),edge=Color.FromArgb(222,227,232);
  static readonly Color dark=Color.FromArgb(32,42,55);
  Ink ink;Config data;string original;int index=-1;
  ListBox list=new ListBox();Pad pad=new Pad();
  TextBox title=new TextBox();ComboBox scope=new ComboBox(),kind=new ComboBox();
  HotBox hot=new HotBox();Label heading,notice,total,caption;
  Button remove,save;bool redrawn,loading,dirty;Font strong,small;
  T Put<T>(T ctrl,int x,int y,int w,int h) where T:Control {
   ctrl.SetBounds(x,y,w,h);Controls.Add(ctrl);return ctrl;
  }
  Label LabelAt(string text,int x,int y,int w,int h,Color color){
   return Put(new Label{Text=text,TextAlign=ContentAlignment.MiddleLeft,ForeColor=color,AutoEllipsis=true},x,y,w,h);
  }
  Button Btn(string text,int x,int y,int w,Action click,bool primary=false){
   var b=Put(new Button{Text=text,FlatStyle=FlatStyle.Flat,BackColor=primary?orange:Color.White,ForeColor=primary?Color.White:dark,Cursor=Cursors.Hand},x,y,w,34);
   b.FlatAppearance.BorderColor=primary?orange:edge;b.Click+=(s,e)=>click();return b;
  }
  public Editor(Ink root){
   ink=root;original=ink.loadedText;data=ink.c;
   SuspendLayout();AutoScaleMode=AutoScaleMode.Dpi;AutoScaleDimensions=new SizeF(96,96);
   Font=new Font("Microsoft YaHei UI",9.5f);strong=new Font(Font,FontStyle.Bold);small=new Font(Font.FontFamily,8.5f);
   Text="RightInk  ·  手势设置";Icon=root.Icon;BackColor=Color.White;ForeColor=dark;
   FormBorderStyle=FormBorderStyle.FixedSingle;MaximizeBox=false;StartPosition=FormStartPosition.CenterScreen;
   ClientSize=new Size(804,574);
   Put(new Panel{BackColor=edge},298,0,1,574);
   LabelAt("我的手势",20,14,120,34,dark).Font=new Font(Font.FontFamily,13,FontStyle.Bold);
   total=LabelAt("",200,14,76,34,muted);total.TextAlign=ContentAlignment.MiddleRight;
   list.BorderStyle=BorderStyle.None;list.DrawMode=DrawMode.OwnerDrawFixed;list.IntegralHeight=false;
   list.ItemHeight=49;Put(list,12,59,274,448);list.DrawItem+=DrawRow;
   list.SelectedIndexChanged+=(s,e)=>{
    if(loading||list.SelectedIndex==index)return;
    if(!CanDiscard()){loading=true;list.SelectedIndex=index;loading=false;return;}
    SelectRule(list.SelectedIndex);
   };
   Btn("＋  新建手势",20,520,257,()=>{if(CanDiscard())SelectRule(-1);});
   heading=LabelAt("",326,14,200,34,dark);heading.Font=new Font(Font.FontFamily,13,FontStyle.Bold);
   Btn("重置轨迹",676,14,100,()=>{DisplayPath();Changed();});
   Put(pad,326,60,450,205);pad.Finished=()=>{redrawn=true;Changed();Feedback();};
   notice=LabelAt("",326,270,452,28,muted);notice.Font=small;
   LabelAt("手势名称",326,305,185,24,muted);LabelAt("适用程序",529,305,190,24,muted);
   Put(title,326,333,186,28);title.MaxLength=40;
   Put(scope,529,333,186,28);scope.DropDownStyle=ComboBoxStyle.DropDown;
   Btn("选取",722,329,54,Browse);
   LabelAt("动作类型",326,377,180,24,muted);caption=LabelAt("快捷键",529,377,245,24,muted);
   kind.DropDownStyle=ComboBoxStyle.DropDownList;kind.Items.AddRange(new object[]{"发送快捷键","打开手势设置","Chrome 扩展程序"});
   Put(kind,326,405,186,28);Put(hot,529,405,247,28);
   LabelAt("选择“全部程序”或填写进程名，例如 chrome.exe。",326,446,450,26,muted).Font=small;
   LabelAt("点击快捷键框后按下组合键，保存后立即生效。",326,472,450,24,muted).Font=small;
   Put(new Panel{BackColor=edge},326,506,450,1);
   remove=Btn("删除手势",326,520,94,RemoveRule);remove.ForeColor=Color.Firebrick;
   Btn("撤销更改",553,520,96,()=>SelectRule(index));
   save=Btn("保存手势",659,520,117,SaveRule,true);
   title.TextChanged+=(s,e)=>Changed();hot.TextChanged+=(s,e)=>Changed();
   scope.TextChanged+=(s,e)=>{Changed();if(!loading)Feedback();};
   kind.SelectedIndexChanged+=(s,e)=>{hot.Visible=caption.Visible=kind.SelectedIndex==0;Changed();};
   FormClosing+=(s,e)=>{if(!ink.quitting&&e.CloseReason==CloseReason.UserClosing&&!CanDiscard())e.Cancel=true;};
   ResumeLayout(true);Rebuild(data.Rules.Length==0?-1:0);
  }
  bool CanDiscard(){return !dirty||MessageBox.Show(this,"放弃尚未保存的更改？","RightInk",MessageBoxButtons.YesNo,MessageBoxIcon.Question)==DialogResult.Yes;}
  void Changed(){if(!loading){dirty=true;save.Enabled=true;}}
  void Browse(){
   using(var dlg=new OpenFileDialog{Filter="应用程序 (*.exe)|*.exe",Title="选择要绑定手势的程序"}){
    if(dlg.ShowDialog(this)==DialogResult.OK)scope.Text=Path.GetFileName(dlg.FileName);
   }
  }
  void Rebuild(int n){
   loading=true;list.BeginUpdate();list.Items.Clear();scope.Items.Clear();scope.Items.Add("全部程序");
   foreach(var r in data.Rules){list.Items.Add(r.Name);if(r.App!="*"&&!scope.Items.Contains(r.App))scope.Items.Add(r.App);}
   total.Text=data.Rules.Length+" 条";list.EndUpdate();SelectRule(n);
  }
  Template GetTemplate(Rule r){return data.Templates.First(t=>t.Sign==r.Sign);}
  void DrawRow(object sender,DrawItemEventArgs e){
   if(e.Index<0||e.Index>=data.Rules.Length)return;
   var r=data.Rules[e.Index];var g=e.Graphics;var b=e.Bounds;bool sel=(e.State&DrawItemState.Selected)!=0;
   using(var fill=new SolidBrush(sel?Color.FromArgb(255,240,230):Color.White))g.FillRectangle(fill,b);
   int mid=b.Top+b.Height/2;g.SmoothingMode=SmoothingMode.AntiAlias;
   var v=Pad.Fit(Points(GetTemplate(r)),new Rectangle(14,mid-12,27,24));
   Stroke(g,v,orange,2);
   var flags=TextFormatFlags.EndEllipsis|TextFormatFlags.NoPrefix|TextFormatFlags.VerticalCenter|TextFormatFlags.SingleLine;
   TextRenderer.DrawText(g,r.Name,strong,new Rectangle(54,b.Top+1,b.Width-58,b.Height/2),dark,flags);
   string action=r.Action=="Settings"?"设置":r.Action=="274 40022"?"浏览器命令":r.Action;
   TextRenderer.DrawText(g,(r.App=="*"?"全部程序":r.App)+"  ·  "+action,small,new Rectangle(54,mid-1,b.Width-58,b.Height/2),muted,flags);
  }

  void SelectRule(int n){
   loading=true;index=n;list.SelectedIndex=n;var r=n<0?null:data.Rules[n];
   heading.Text=n<0?"新建手势":"编辑手势";
   title.Text=n<0?"":r.Name;scope.Text=n<0||r.App=="*"?"全部程序":r.App;
   kind.SelectedIndex=n<0?0:r.Action=="Settings"?1:r.Action=="274 40022"?2:0;
   hot.Text=n>=0&&kind.SelectedIndex==0?r.Action:"";
   remove.Enabled=n>=0;DisplayPath();loading=false;dirty=false;save.Enabled=false;
  }
  void DisplayPath(){
   pad.raw=index<0?new List<Point>():Pad.Fit(Points(GetTemplate(data.Rules[index])),new Rectangle(28,24,pad.Width-56,pad.Height-48));
   redrawn=false;pad.Invalidate();Feedback();
  }
  string AppName(){var app=scope.Text.Trim();return app=="全部程序"?"*":app;}
  void Feedback(){
   notice.ForeColor=muted;
   notice.Text="圆点为起点，箭头为终点。直接在画板上重新绘制即可替换。";
   if(!redrawn)return;
   if(!LongEnough()){Warn("请画一条更长的轨迹。");return;}
   var hit=ink.Match(pad.raw.ToArray(),AppName());
   notice.Text=hit==null?"已录入新轨迹，可继续绘制以替换。":"现有匹配  ·  "+hit.Name+"  /  "+(hit.App=="*"?"全部程序":hit.App);
  }
  bool LongEnough(){return pad.raw.Count>1&&pad.raw.Any(p=>Dist(p,pad.raw[0])>=12);}
  void Warn(string s){notice.ForeColor=Color.Firebrick;notice.Text=s;}
  void RemoveRule(){
   if(index<0||MessageBox.Show(this,"删除手势「"+data.Rules[index].Name+"」？","RightInk",MessageBoxButtons.YesNo,MessageBoxIcon.Question)!=DialogResult.Yes)return;
   try{Apply(true);}catch(Exception e){Warn(e.Message);}
  }
  void SaveRule(){try{Apply(false);}catch(Exception e){Warn(e.Message);}}
  void Apply(bool deleting){
   var next=new JavaScriptSerializer().Deserialize<Config>(original);
   var rules=next.Rules.ToList();var templates=next.Templates.ToList();
   Rule old=index<0?null:rules[index];int n=index<0?rules.Count:index;
   if(old!=null)rules.RemoveAt(index);
   if(!deleting){
    string app=AppName(),name=title.Text.Trim();
    if(name.Length==0)throw new Exception("请填写手势名称。");
    if(app!="*"&&(!app.EndsWith(".exe",StringComparison.OrdinalIgnoreCase)||app.Length<=4||app.IndexOfAny(Path.GetInvalidFileNameChars())>=0))
     throw new Exception("请填写进程名（如 chrome.exe），或选择全部程序。");
    string action=kind.SelectedIndex==1?"Settings":kind.SelectedIndex==2?"274 40022":hot.Text;
    if(String.IsNullOrEmpty(action))throw new Exception("请点击快捷键框并按下要发送的按键。");
    if(action=="274 40022"&&!app.Equals("chrome.exe",StringComparison.OrdinalIgnoreCase))throw new Exception("Chrome 扩展程序动作只能绑定到 chrome.exe。");
    string sign=old==null?null:old.Sign;
    if(redrawn||old==null){
     if(!LongEnough())throw new Exception("请先在画板上画一个手势。");
     var pts=pad.raw.ToArray();var shape=new Shape(pts);
     var overlaps=rules.Where(r=>app=="*"||Applies(r,app)).ToList();
     var similar=overlaps.FirstOrDefault(r=>shape.Score(ink.shapes[r.Sign])<.085);
     if(similar!=null&&String.Equals(similar.App,app,StringComparison.OrdinalIgnoreCase))
      throw new Exception("轨迹与「"+similar.Name+"」过于相似，请重画或编辑原手势。");
     var shared=rules.FirstOrDefault(r=>shape.Score(ink.shapes[r.Sign])<.045);
     if(shared!=null)sign=shared.Sign;
     else{
      sign="G"+Guid.NewGuid().ToString("N");
      var coords=pts.SelectMany(p=>new[]{p.X,p.Y}).ToArray();
      templates.Add(new Template{Sign=sign,Data=coords});
     }
    }
    if(rules.Any(r=>r.Sign==sign&&String.Equals(r.App,app,StringComparison.OrdinalIgnoreCase)))
     throw new Exception("该应用已有相同手势，请修改现有规则。");
    rules.Insert(n,new Rule{Sign=sign,Name=name,App=app,Action=action});
   }
   next.Rules=rules.ToArray();
   next.Templates=templates.Where(t=>rules.Any(r=>r.Sign==t.Sign)).ToArray();
   ink.Commit(next,original);original=ink.loadedText;data=ink.c;
   Rebuild(Math.Min(n,rules.Count-1));
   notice.ForeColor=Color.FromArgb(15,121,89);notice.Text=deleting?"已删除，配置已生效。":"已保存，手势已生效。";
  }
 }
 void Run(Rule r,IntPtr target){
  if(r==null||target!=GetForegroundWindow())return;
  if(r.Action=="Settings"){Settings();return;}
  if(r.Action=="274 40022"){PostMessage(target,274,(IntPtr)40022,IntPtr.Zero);return;}
  var keys=KeysFor(r.Action).Where(k=>GetAsyncKeyState(k)>=0).ToArray();
  foreach(byte k in keys)keybd_event(k,0,0,UIntPtr.Zero);
  foreach(byte k in keys.Reverse())keybd_event(k,0,2,UIntPtr.Zero);
 }
 bool Allowed(){
  target=GetForegroundWindow();int pid;GetWindowThreadProcessId(target,out pid);
  using(var proc=Process.GetProcessById(pid))app=proc.ProcessName+".exe";
  if(c.Exclude.Contains(app,StringComparer.OrdinalIgnoreCase))return false;
  Rect r;var b=Screen.FromHandle(target).Bounds;
  return !(c.IgnoreFullScreen&&GetWindowRect(target,out r)&&r.x<=b.Left&&r.y<=b.Top&&r.r>=b.Right&&r.b>=b.Bottom);
 }
 readonly List<Point> path=new List<Point>();
 Callback callback;IntPtr hook,target;string app;bool held,drawing,paused;
 Timer refresh=new Timer{Interval=15};
 Timer timer=new Timer();NotifyIcon tray; Rule result;
 void ClearStroke(){refresh.Stop();timer.Stop();held=drawing=false;path.Clear();previousText=null;trace.HideLayer();label.HideLayer();}
 void TimeoutStroke(){
  if(drawing||!held)return;
  ClearStroke();
  mouse_event(8,0,0,0,UIntPtr.Zero);
 }
 void AddPoint(Point p){
  if(p==path.Last())return;
  if(!drawing&&Dist(p,path[0])<c.StartDistance)return;
  if(!drawing){timer.Stop();drawing=true;}
  if(!refresh.Enabled)refresh.Start();
  path.Add(p);
 }
 IntPtr Hook(int n,IntPtr w,IntPtr l){
  int m=(int)w;
  if(n>=0&&(held||m==516)&& (Marshal.ReadInt32(l,12)&1)==0){
   Point p=new Point(Marshal.ReadInt32(l),Marshal.ReadInt32(l,4));
   if(m==516&&!held&&!paused&&GetAsyncKeyState(1)>=0){
    try{if(!IsControl(p)&&Allowed()){
     held=true;path.Add(p);timer.Interval=c.Timeout;timer.Start();return (IntPtr)1;
    }}catch{ClearStroke();}
   }else if(held&&m==512){AddPoint(p);}
   else if(held&&m==517){
    AddPoint(p);var pts=path.ToArray();var h=target;var name=app;
    ClearStroke();
    if(pts.Length==1){mouse_event(8,0,0,0,UIntPtr.Zero);mouse_event(16,0,0,0,UIntPtr.Zero);}
    else BeginInvoke((Action)(()=>Run(Match(pts,name),h)));
    return (IntPtr)1;
   }
  }
  return CallNextHookEx(hook,n,w,l);
 }
 Layer trace,label;
 string previousText;Rectangle previousBounds;
 static PointF Mid(PointF a,PointF b){return new PointF((a.X+b.X)/2,(a.Y+b.Y)/2);}
 static void Stroke(Graphics g,List<Point> points,Color color,int width){
  var v=new List<PointF>();v.Add(points[0]);
  for(int i=1;i<points.Count-1;i++)
   if(Dist(v[v.Count-1],points[i])>=2.8)v.Add(points[i]);
  PointF end=points[points.Count-1];
  if(Dist(v.Last(),end)>0)v.Add(end);
  if(v.Count<2)return;
  using(var pen=new Pen(color,width))
  using(var fill=new SolidBrush(color))
  using(var line=new GraphicsPath()){
   pen.LineJoin=LineJoin.Round;pen.StartCap=pen.EndCap=LineCap.Round;
   PointF prev=v[0];
   for(int i=1;i<v.Count-1;i++){
    var a=v[i-1];var b=v[i];var d=v[i+1];var next=Mid(b,d);
    double dot=(b.X-a.X)*(d.X-b.X)+(b.Y-a.Y)*(d.Y-b.Y);
    if(dot<=0){line.AddLine(prev,b);line.AddLine(b,next);}
    else line.AddBezier(prev,new PointF((prev.X+2*b.X)/3,(prev.Y+2*b.Y)/3),
        new PointF((next.X+2*b.X)/3,(next.Y+2*b.Y)/3),next);
    prev=next;
   }
   line.AddLine(prev,end);
   g.DrawPath(pen,line);
   int k=v.Count-2;
   while(k>0&&Dist(v[k],end)<width*4)k--;
   double len=Dist(v[k],end);if(len<2)return;
   float dx=(float)((end.X-v[k].X)/len),dy=(float)((end.Y-v[k].Y)/len);
   float length=(float)Math.Min(width*4.6,len+width),half=length*.39f;
   float x=end.X-dx*length,y=end.Y-dy*length;
   g.FillPolygon(fill,new[]{new PointF(end.X+dx*width*.6f,end.Y+dy*width*.6f),
    new PointF(x-dy*half,y+dx*half),new PointF(x+dx*length*.18f,y+dy*length*.18f),
    new PointF(x+dy*half,y-dx*half)});
  }
 }
 void Render(bool verify){
  var color=ColorTranslator.FromHtml(result==null?c.FailColor:c.Color);
  int gap=c.Width*6+4;
  var area=Rectangle.FromLTRB(path.Min(p=>p.X)-gap,path.Min(p=>p.Y)-gap,
   path.Max(p=>p.X)+gap,path.Max(p=>p.Y)+gap);
  trace.PaintFrame(area,g=>Stroke(g,path,color,c.Width),verify);
  var screen=Screen.FromPoint(path.Last()).Bounds;
  string msg=result==null?"未匹配":result.Name;
  if(previousText==msg&&previousBounds==screen)return;
  int w=Math.Min(screen.Width,(msg.Length+2)*c.FontSize*2),h=Math.Min(screen.Height,c.FontSize*2+8);
  int center=screen.Bottom-Math.Max(h/2,Math.Min(screen.Height-h/2,c.Offset));
  var box=new Rectangle(screen.Left+(screen.Width-w)/2,center-h/2,w,h);
  label.PaintFrame(box,g=>{
   using(var font=new Font("Microsoft YaHei UI",c.FontSize,FontStyle.Bold,GraphicsUnit.Pixel))
   using(var brush=new SolidBrush(color))
   using(var format=new StringFormat{Alignment=StringAlignment.Center,LineAlignment=StringAlignment.Center,FormatFlags=StringFormatFlags.NoWrap}){
    g.DrawString(msg,font,brush,box,format);
   }
  },verify);
  previousText=msg;previousBounds=screen;
 }
 static Point[] Sample(){return Points(new Template{Data=new int[]{33,273,46,266,73,257,113,247,156,239,184,236,230,234,281,233,270,246,249,265,217,292,189,315,155,345,129,374,109,404,99,424,94,437,94,442,99,444,131,444,178,438,222,432,273,428,311,426,361,426}});}
 void CheckZ(){
  var sample=Sample();
  foreach(double sx in new[]{.45,.75,1,1.4,2.0})
   foreach(double sy in new[]{.75,1,1.25}){
    var a=sample.Select((v,k)=>new Point((int)(v.X*sx)-140+(k%3),(int)(v.Y*sy)-200+k%2)).ToArray();
    if(Match(a,"*")==null||Match(a,"*").Sign!="Z")throw new Exception("Z aspect "+sx+" "+sy);
   }
  if(Match(sample,"*").Sign!="Z")throw new Exception("Z screenshot");
  foreach(var data in new[]{new[]{0,0,100,0,0,100},new[]{0,0,100,0,0,100,12,100},
    new[]{0,0,100,0,0,0,100,0},new[]{0,0,100,0,100,100,0,100,0,0},
    new[]{0,0,100,100,0,200,100,300},new[]{0,0,10,50,100,100,10,150,100,200}}){
   var r=Match(Points(new Template{Data=data}),"*");
   if(r!=null&&r.Sign=="Z")throw new Exception("false Z");
  }
  Console.WriteLine("Z tests passed");
 }
 [DllImport(U)] static extern IntPtr WindowFromPoint(Point point);
 [DllImport(U)] static extern IntPtr GetAncestor(IntPtr hwnd,uint flag);
 [DllImport(U,CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd,System.Text.StringBuilder text,int capacity);
 [DllImport(U)] static extern bool DestroyIcon(IntPtr icon);
 static readonly int ownId=Process.GetCurrentProcess().Id;
 static bool IsControl(Point p){
  IntPtr w=GetAncestor(WindowFromPoint(p),2);int pid;GetWindowThreadProcessId(w,out pid);
  if(pid==ownId)return true;
  var name=new System.Text.StringBuilder(96);GetClassName(w,name,name.Capacity);
  switch(name.ToString()){
   case "Shell_TrayWnd":case "Shell_SecondaryTrayWnd":case "NotifyIconOverflowWindow":
   case "TopLevelWindowForOverflowXamlIsland":case "#32768":return true;
  }
  return false;
 }
 static Icon MakeIcon(){
  using(var bmp=new Bitmap(48,48))
  using(var g=Graphics.FromImage(bmp))
  using(var pen=new Pen(Color.White,5))
  using(var fill=new SolidBrush(Color.FromArgb(228,106,51))){
   g.SmoothingMode=SmoothingMode.AntiAlias;
   g.FillEllipse(fill,1,1,46,46);pen.StartCap=pen.EndCap=LineCap.Round;pen.LineJoin=LineJoin.Round;
   g.DrawLines(pen,new[]{new Point(12,31),new Point(32,13),new Point(32,29)});
   g.DrawLine(pen,32,13,17,13);
   IntPtr h=bmp.GetHicon();
   try{using(var icon=Icon.FromHandle(h))return (Icon)icon.Clone();}finally{DestroyIcon(h);}
  }
 }
 System.Threading.EventWaitHandle openSignal,quitSignal;
 bool quitting;
 void OpenPanel(){
  if(editor!=null&&editor.Visible)editor.BringToFront();
  if(!Visible)Show();
  WindowState=FormWindowState.Normal;BringToFront();Activate();
 }
 void Quit(){
  if(quitting)return;
  quitting=true;
  if(hook!=IntPtr.Zero){UnhookWindowsHookEx(hook);hook=IntPtr.Zero;}
  tray.Visible=false;ClearStroke();Application.ExitThread();
 }
 void InitPanel(){
  Text="RightInk  ·  右键手势";FormBorderStyle=FormBorderStyle.FixedDialog;MaximizeBox=false;
  MinimizeBox=false;StartPosition=FormStartPosition.CenterScreen;
  AutoScaleMode=AutoScaleMode.Dpi;AutoScaleDimensions=new SizeF(96,96);
  Font=new Font("Microsoft YaHei UI",9f);ClientSize=new Size(352,152);BackColor=Color.White;
  Icon=MakeIcon();
  var status=new Label{Left=20,Top=17,Width=315,Height=30,Font=new Font(Font.FontFamily,12,FontStyle.Bold)};
  var hint=new Label{Text="关闭此窗口后手势仍生效。双击程序可再次打开。",Left=20,Top=47,Width=320,Height=22,ForeColor=Color.DimGray};
  var toggle=new Button{Left=20,Top=98,Width=95,Height=33};
  var edit=new Button{Text="手势设置",Left=127,Top=98,Width=95,Height=33};
  var exit=new Button{Text="退出程序",Left=234,Top=98,Width=95,Height=33};
  var login=new CheckBox{Text="开机自启",Left=21,Top=70,AutoSize=true,AutoCheck=false};
  Controls.AddRange(new Control[]{status,hint,login,toggle,edit,exit});
  FormClosing+=(s,e)=>{if(!quitting&&e.CloseReason==CloseReason.UserClosing){e.Cancel=true;Hide();}};
  var menu=new ContextMenuStrip();
  menu.Items.Add("打开 RightInk",null,(s,e)=>OpenPanel());
  var pause=new ToolStripMenuItem("暂停手势"){CheckOnClick=true};
  menu.Items.Add(pause);menu.Items.Add("手势设置",null,(s,e)=>Settings());
  var startup=new ToolStripMenuItem("开机自启");
  menu.Items.Add(startup);
  Action refreshLogin=()=>{
   try{
    bool registered=LoginStart.Registered();
    bool blocked=registered && LoginStart.DisabledByWindows();
    login.Checked=startup.Checked=registered && !blocked;
    login.Text=startup.Text=blocked?"开机自启（Windows 已禁用）":"开机自启";
    login.Enabled=startup.Enabled=true;
   }catch{
    login.Checked=startup.Checked=false;
    login.Text=startup.Text="开机自启（无法读取）";
    login.Enabled=startup.Enabled=false;
   }
  };
  EventHandler toggleLogin=(s,e)=>{
   try{
    bool enable=!LoginStart.Registered() || LoginStart.DisabledByWindows();
    LoginStart.Set(enable);
    if(enable && LoginStart.DisabledByWindows())
     MessageBox.Show("请在 Windows 设置 → 应用 → 启动中启用 RightInk。","RightInk");
    else if(enable)LoginStart.OfferMigration();
   }catch(Exception ex){
    MessageBox.Show("无法更改开机自启。\n"+ex.Message,"RightInk",MessageBoxButtons.OK,MessageBoxIcon.Warning);
   }finally{refreshLogin();}
  };
  startup.Click+=toggleLogin;login.Click+=toggleLogin;
  menu.Opening+=(s,e)=>refreshLogin();Activated+=(s,e)=>refreshLogin();
  refreshLogin();
  menu.Items.Add(new ToolStripSeparator());menu.Items.Add("退出程序",null,(s,e)=>Quit());
  tray=new NotifyIcon{Icon=Icon,ContextMenuStrip=menu};
  Action sync=()=>{
   paused=pause.Checked;toggle.Text=paused?"恢复手势":"暂停手势";
   status.Text=paused?"右键手势已暂停":"右键手势已开启";
   status.ForeColor=paused?Color.DimGray:Color.FromArgb(17,123,91);
   tray.Text="RightInk · "+status.Text;
  };
  pause.CheckedChanged+=(s,e)=>sync();toggle.Click+=(s,e)=>pause.Checked=!pause.Checked;
  exit.Click+=(s,e)=>Quit();edit.Click+=(s,e)=>Settings();
  tray.MouseClick+=(s,e)=>{if(e.Button==MouseButtons.Left)OpenPanel();};
  sync();
 }
 void Start(bool smoke,bool background){
  trace=new Layer();label=new Layer();
  InitPanel();
  var handle=Handle;timer.Tick+=(s,e)=>TimeoutStroke();
  DateTime modified=File.GetLastWriteTimeUtc(file);int last=0;
  int tick=0;var reload=new Timer{Interval=200};
  refresh.Tick+=(s,e)=>{
   refresh.Stop();
   if(drawing&&(previousText==null||last!=path.Count)){
    last=path.Count;result=Match(path.ToArray(),app);
    try{Render(false);}catch{trace.HideLayer();label.HideLayer();previousText=null;}
   }else if(!drawing)last=0;
  };
  reload.Tick+=(s,e)=>{
   if(quitSignal.WaitOne(0)){Quit();return;}
   if(openSignal.WaitOne(0))OpenPanel();
   if(++tick<5)return;tick=0;
   if(!held){
    var time=File.GetLastWriteTimeUtc(file);
    if(time!=modified){
     modified=time;
     try{if(File.ReadAllText(file)!=loadedText)LoadConfig();tray.Text="RightInk · 右键手势";}
     catch{tray.Text="配置有误，仍使用上次设置";tray.ShowBalloonTip(3000,"RightInk",tray.Text,ToolTipIcon.Warning);}
    }
   }
  };
  if(smoke){
   held=true;path.Add(Sample()[0]);timer.Interval=c.Timeout;timer.Start();foreach(var pt in Sample().Skip(1))AddPoint(pt);TimeoutStroke();if(!drawing||!held||timer.Enabled)throw new Exception("hold");result=Match(path.ToArray(),"test");
   Render(true);ClearStroke();reload.Dispose();refresh.Dispose();timer.Dispose();tray.Dispose();trace.Dispose();label.Dispose();return;
  }
  callback=Hook;hook=SetWindowsHookEx(14,callback,GetModuleHandle(null),0);
  try{
   if(hook==IntPtr.Zero)throw new System.ComponentModel.Win32Exception();
   tray.Visible=true;reload.Start();if(!background)OpenPanel();Application.Run();
  }finally{if(hook!=IntPtr.Zero)UnhookWindowsHookEx(hook);trace.Dispose();label.Dispose();reload.Dispose();refresh.Dispose();timer.Dispose();tray.Dispose();}
 }
 void Variations(){
  var rng=new Random(42);
  foreach(var temp in c.Templates){
   int ok=0,other=0;
   for(int pass=0;pass<100;pass++){
    var pts=new List<Point>();var source=Points(temp);
    double sx=.55+rng.NextDouble()*1.2,sy=.65+rng.NextDouble()*.95,tilt=(rng.NextDouble()-.5)*.27;
    for(int j=1;j<source.Length;j++){
     Point u=source[j-1],v=source[j];int n=rng.Next(7,25);
     double bend=(rng.NextDouble()-.5)*.17;
     for(int i=0;i<=n;i++){
      double t=(double)i/n,b=bend*Math.Sin(t*Math.PI);
      double x=sx*(u.X+(v.X-u.X)*t-b*(v.Y-u.Y)),y=sy*(u.Y+(v.Y-u.Y)*t+b*(v.X-u.X));
      var p=new Point((int)Math.Round(x-tilt*y+300),(int)Math.Round(y+tilt*x-80));
      if(pts.Count==0||pts.Last()!=p)pts.Add(p);
     }
    }
    Rule r=Match(pts.ToArray(),"Chrome.exe");
    if(r!=null&&r.Sign==temp.Sign)ok++;else if(r!=null)other++;
   }
   if(other>0||ok<90)throw new Exception("variation "+temp.Sign);
   Console.WriteLine(temp.Sign+" "+ok+"/100 wrong "+other);
  }
 }
 void Check(){Variations();
  foreach(var r in c.Rules){
   var p=Points(c.Templates.First(t=>t.Sign==r.Sign));
   for(int i=1;i<=4;i++){
    var a=p.Select((v,k)=>new Point(v.X*i-350+k%2,v.Y*i+100-k%3)).ToArray();
    if(Match(a,r.App)!=r)throw new Exception(r.Sign);
   }
  }
  if(Match(new[]{Point.Empty,new Point(90,90)},"*")!=null||Match(Points(c.Templates.First(t=>t.Sign=="P")),"other.exe")!=null)throw new Exception("negative");
 }
 // The previous release has a cooperative exit signal. A stale Win32
 // process entry alone is not evidence that an instance is still active.
 static void ClosePrevious(string previous){
  System.Threading.EventWaitHandle stop;
  if(!System.Threading.EventWaitHandle.TryOpenExisting(previous+".quit",out stop))return;
  using(stop)stop.Set();
  for(int i=0;i<60;i++){
   System.Threading.Mutex existing;
   if(!System.Threading.Mutex.TryOpenExisting(previous,out existing))return;
   existing.Dispose();System.Threading.Thread.Sleep(50);
  }
  throw new Exception("旧版仍在退出。请稍后再次启动 RightInk。");
 }
 [STAThread] static int Main(string[] args){
  SetProcessDPIAware();Application.EnableVisualStyles();
  bool test=args.Contains("--test"),exit=args.Contains("--exit"),bg=args.Contains("--background");
  try{
   if(test){using(var f=new Ink()){f.LoadConfig();if(args.Contains("--regression")){f.Check();f.CheckZ();}f.Start(true,true);}return 0;}
   string sid=System.Security.Principal.WindowsIdentity.GetCurrent().User.Value;
   string id="Local\\RightInk.v5."+sid;
   bool first;
   using(var mutex=new System.Threading.Mutex(false,id,out first))
   using(var open=new System.Threading.EventWaitHandle(false,System.Threading.EventResetMode.AutoReset,id+".open"))
   using(var quit=new System.Threading.EventWaitHandle(false,System.Threading.EventResetMode.AutoReset,id+".quit")){
    if(exit){if(!first)quit.Set();return 0;}
    if(!first){if(!bg)open.Set();return 0;}
    if(Process.GetProcessesByName("MouseInc").Length>0){MessageBox.Show("请先从托盘退出 MouseInc，再启动 RightInk。","RightInk");return 2;}
    using(var f=new Ink()){
     f.openSignal=open;f.quitSignal=quit;
     f.LoadConfig();ClosePrevious("Local\\RightInk.v4."+sid);ClosePrevious("Local\\RightInk.v3."+sid);f.Start(false,bg);
    }
   }
   return 0;
  }catch(Exception ex){if(test||bg)Console.Error.WriteLine(ex);else MessageBox.Show(ex.Message,"RightInk");return 1;}
 }
}



