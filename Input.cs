using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;
using Thread=System.Threading.Thread;

partial class RightInc {
 [DllImport(U)] static extern bool GetClientRect(IntPtr w,out Rect r);
 [DllImport(U)] static extern bool ClientToScreen(IntPtr w,ref Point p);
 [DllImport(U)] static extern bool IsZoomed(IntPtr w);
 [DllImport(U)] static extern int GetWindowLong(IntPtr w,int index);
 [DllImport(U)] static extern IntPtr GetShellWindow();
 [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access,bool inherit,int pid);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode)]
 static extern bool QueryFullProcessImageName(IntPtr process,int flags,StringBuilder path,ref int length);
 [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
 [DllImport(U)] static extern bool RegisterHotKey(IntPtr window,int id,uint modifiers,uint key);
 [DllImport(U)] static extern bool UnregisterHotKey(IntPtr window,int id);
 [StructLayout(LayoutKind.Sequential)] struct MouseData {
  public int x,y,data,flags,time;public UIntPtr extra;
 }
 [StructLayout(LayoutKind.Sequential)] struct Input { public int type;public MouseData mouse; }
 [DllImport(U)] static extern uint SendInput(uint count,Input[] inputs,int size);
 static readonly Input[] clickPair={new Input{mouse=new MouseData{flags=8}},new Input{mouse=new MouseData{flags=16}}};
 const int Hotkey=0x5249;
 sealed class Context {
  public IntPtr Window;
  public int Pid,Stamp;
  public string App,Reason;
  public Config Options;
 }
 volatile Context current;
 volatile bool stopping;
 volatile bool hookReady;
 Thread inputThread;
 Action showState;
 ToolStripMenuItem manual;
 bool hotkeySet;
 string recentApp;
 static string ImageName(int pid){
  IntPtr h=OpenProcess(0x1000,false,pid);
  if(h==IntPtr.Zero)return null;
  try{
   int size=1024;var text=new StringBuilder(size);
   return QueryFullProcessImageName(h,0,text,ref size)?Path.GetFileName(text.ToString()):null;
  }finally{CloseHandle(h);}
 }
 static string ClassOf(IntPtr w){
  var name=new StringBuilder(128);GetClassName(w,name,name.Capacity);return name.ToString();
 }
 static bool CoversDisplay(IntPtr w){
  Rect r;var origin=Point.Empty;
  if(!GetClientRect(w,out r)||!ClientToScreen(w,ref origin))return false;
  string cls=ClassOf(w);
  bool desktop=w==GetShellWindow()||cls=="Progman"||cls=="WorkerW"||cls=="Shell_TrayWnd"||cls=="Shell_SecondaryTrayWnd";
  bool framed=IsZoomed(w)&&(GetWindowLong(w,-16)&0x00C00000)==0x00C00000;
  return PausePolicy.FullScreen(new Rectangle(origin.X,origin.Y,r.r,r.b),Screen.FromHandle(w).Bounds,desktop,framed);
 }
 // All process lookups, monitor queries and tray updates stay off the hook.
 void UpdateContext(){
  IntPtr w=GetForegroundWindow();int pid=0;
  var old=current;
  var next=new Context{Window=w,Options=c};
  try{
   if(w!=IntPtr.Zero)GetWindowThreadProcessId(w,out pid);
   next.Pid=pid;
   if(pid>0){
    next.App=old!=null && old.Window==w && old.Pid==pid && old.App!=null?old.App:ImageName(pid);
    if(pid!=ownId && next.App!=null && !IsShellClass(ClassOf(w)) && w!=GetShellWindow())recentApp=next.App;
   }
   next.Reason=PausePolicy.Reason(paused,next.App,c.Exclude,c.IgnoreFullScreen,
      c.IgnoreFullScreen && pid!=ownId && w!=IntPtr.Zero && CoversDisplay(w));
  }catch{next.Reason="自动暂停 · 无法识别窗口";}
  next.Stamp=Environment.TickCount;
  current=next;
  if(showState!=null)showState();
 }
 static bool IsShellClass(string cls){
  switch(cls){
   case "Shell_TrayWnd":case "Shell_SecondaryTrayWnd":case "NotifyIconOverflowWindow":
   case "TopLevelWindowForOverflowXamlIsland":case "#32768":return true;
  }
  return false;
 }
 static uint Age(int stamp){return unchecked((uint)(Environment.TickCount-stamp));}
 bool SameTarget(Context start){
  var now=current;
  return !stopping && now!=null && now.Reason=="" && now.Options==start.Options &&
    start.Window==now.Window && start.Pid==now.Pid && Age(now.Stamp)<600 && GetForegroundWindow()==start.Window;
 }
 bool CanStart(Context now,Point p){
  if(now==null||!SameTarget(now)||now.Pid==ownId||GetAsyncKeyState(1)<0)return false;
  IntPtr child=WindowFromPoint(p),root=GetAncestor(child,2);int pid,rootPid;
  if(child==IntPtr.Zero||root==IntPtr.Zero)return false;
  GetWindowThreadProcessId(child,out pid);GetWindowThreadProcessId(root,out rootPid);
  // A launcher can be under the cursor without being foreground yet.
  // Never swallow the press on another process or on a popup menu.
  return pid==rootPid && PausePolicy.CanCapture(now.Reason,now.Pid,pid,
    IsShellClass(ClassOf(root))||IsShellClass(ClassOf(child)),Age(now.Stamp));
 }
 protected override void WndProc(ref Message m){
  if(m.Msg==0x312 && m.WParam.ToInt32()==Hotkey && manual!=null){manual.Checked=!manual.Checked;return;}
  base.WndProc(ref m);
 }
 // The following capture state belongs exclusively to the hook message loop.
 Callback callback;
 IntPtr hook;
 Timer pulse;
 Context capture;
 StrokeBuffer stroke;
 int began;
 bool changed,discardUp;
 volatile bool held;
 volatile bool frameQueued;
 int sequence;
 void Drop(bool discard){
  pulse.Stop();discardUp=discard;held=false;capture=null;stroke=null;changed=false;
  Dispatch(ClearStroke);
 }
 void Dispatch(Action action){
  if(stopping)return;
  try{BeginInvoke((Action)(()=>{if(!stopping)action();}));}
  catch(InvalidOperationException){}
 }
 void Pulse(){
  if(!held)return;
  if(!SameTarget(capture)){Drop(true);return;}
  if(!stroke.Drawing){
   if(Age(began)>=(uint)capture.Options.Timeout){
    var start=capture;Drop(false);
    if(CanStart(start,Cursor.Position))mouse_event(8,0,0,0,UIntPtr.Zero);
    else discardUp=true;
   }
   return;
  }
  if(!changed||frameQueued)return;
  frameQueued=true;changed=false;
  var pts=stroke.Points.ToArray();var ctx=capture;int id=sequence;
  Dispatch(()=>{
   try{
    if(held && id==System.Threading.Volatile.Read(ref sequence) && SameTarget(ctx)){
     path.Clear();path.AddRange(pts);result=Match(pts,ctx.App);Render(false);
    }
   }catch{ClearStroke();}
   finally{frameQueued=false;}
  });
 }
 IntPtr Hook(int n,IntPtr w,IntPtr l){
  int m=(int)w;
  if(n<0 || stopping || (m!=516 && m!=517 && !(held && m==512)) || (Marshal.ReadInt32(l,12)&1)!=0)
   return CallNextHookEx(hook,n,w,l);
  try{
   var p=new Point(Marshal.ReadInt32(l),Marshal.ReadInt32(l,4));
   if(m==516){
    if(held)Drop(false);
    discardUp=false;
    var now=current;
    if(CanStart(now,p)){
     capture=now;stroke=new StrokeBuffer();stroke.Points.Add(p);
     began=Environment.TickCount;System.Threading.Interlocked.Increment(ref sequence);
     held=true;pulse.Start();return (IntPtr)1;
    }
   }else if(m==517 && discardUp){
    discardUp=false;return (IntPtr)1;
   }else if(held){
    stroke.Append(p,capture.Options.StartDistance);changed=true;
    if(m==517){
     var start=capture;var points=stroke.Points;Drop(false);
     if(SameTarget(start)){
      if(points.Count==1){
       // Keep both halves of an ordinary click together, outside the callback.
       var local=start;int stamp=Environment.TickCount;
       worker.BeginInvoke((Action)(()=>{
        if(!held && Age(stamp)<150 && CanStart(local,Cursor.Position))
         SendInput(2,clickPair,Marshal.SizeOf(typeof(Input)));
       }));
      }else Dispatch(()=>{if(SameTarget(start))Run(Match(points.ToArray(),start.App),start.Window);});
     }
     return (IntPtr)1;
    }
   }
  }catch{if(held)Drop(false);}
  return CallNextHookEx(hook,n,w,l);
 }
 Control worker;
 void Pump(){
  try{
   using(worker=new Control())
   using(pulse=new Timer{Interval=16})
   using(var quitTimer=new Timer{Interval=150}){
    var handle=worker.Handle;
    pulse.Tick+=(s,e)=>{try{Pulse();}catch{Drop(true);}};
    quitTimer.Tick+=(s,e)=>{if(stopping)Application.ExitThread();};
    callback=Hook;hook=SetWindowsHookEx(14,callback,GetModuleHandle(null),0);
    if(hook==IntPtr.Zero)throw new System.ComponentModel.Win32Exception();
    try{hookReady=true;quitTimer.Start();Application.Run();}
    finally{hookReady=false;UnhookWindowsHookEx(hook);hook=IntPtr.Zero;held=false;}
   }
  }catch(Exception ex){
   Dispatch(()=>{ClearStroke();MessageBox.Show("无法启动鼠标手势，已保留原生右键。\n"+ex.Message,"RightInc");});
  }
 }
 void StartInput(){
  inputThread=new Thread(Pump){IsBackground=true,Name="RightInc mouse"};
  inputThread.SetApartmentState(System.Threading.ApartmentState.STA);
  inputThread.Start();
 }
}
