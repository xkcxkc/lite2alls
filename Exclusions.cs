using System;
using System.Drawing;
using System.Linq;
using System.Windows.Forms;
using System.Web.Script.Serialization;

partial class RightInc {
 static Config ReadOptions(string json){
  var serializer=new JavaScriptSerializer();
  var cfg=serializer.Deserialize<Config>(json);
  if(cfg.Exclude==null){
   var raw=serializer.DeserializeObject(json) as System.Collections.Generic.Dictionary<string,object>;
   object names;
   if(raw!=null && raw.TryGetValue("Excludes",out names))
    cfg.Exclude=serializer.ConvertToType<string[]>(names);
  }
  if(cfg.Exclude==null)throw new ArgumentException("配置缺少排除名单。");
  cfg.Exclude=PausePolicy.Names(cfg.Exclude,cfg.ExclusionVersion<1);
  cfg.ExclusionVersion=1;
  return cfg;
 }
 Form exclusions;
 void ShowExclusions(){
  if(exclusions!=null && !exclusions.IsDisposed){exclusions.WindowState=FormWindowState.Normal;exclusions.Activate();return;}
  var expected=loadedText;var data=ReadOptions(expected);var previous=recentApp;
  var f=exclusions=new Form{Text="RightInc  ·  自动暂停",Icon=Icon,StartPosition=FormStartPosition.CenterScreen,
   FormBorderStyle=FormBorderStyle.FixedDialog,MaximizeBox=false,MinimizeBox=false,BackColor=Color.White};
  f.SuspendLayout();f.AutoScaleMode=AutoScaleMode.Dpi;f.AutoScaleDimensions=new SizeF(96,96);
  f.Font=new Font("Microsoft YaHei UI",9.5f);f.ClientSize=new Size(460,427);
  var full=new CheckBox{Text="全屏应用自动暂停",Checked=data.IgnoreFullScreen,AutoSize=true,Left=22,Top=21};
  var hint=new Label{Text="退出全屏或切换应用后自动恢复，手动暂停优先。",ForeColor=Color.DimGray,Left=22,Top=49,Width=420,Height=26};
  var heading=new Label{Text="排除名单",Left=22,Top=86,Width=92,Height=26,Font=new Font(f.Font,FontStyle.Bold)};
  var tip=new Label{Text="名单中的程序保留原生右键。",Left=114,Top=86,Width=324,Height=26,ForeColor=Color.DimGray};
  var list=new ListBox{Left=22,Top=115,Width=280,Height=154,IntegralHeight=false,HorizontalScrollbar=true,Sorted=true};
  list.Items.AddRange(data.Exclude);
  var input=new TextBox{Left=22,Top=283,Width=280};
  var note=new Label{Left=22,Top=317,Width=416,Height=45,Text="输入程序名，例如 GeekDesk.exe，或浏览选择程序。",ForeColor=Color.DimGray};
  var remove=new Button{Text="移除选中项",Left=313,Top=115,Width=125,Height=33,Enabled=false};
  var browse=new Button{Text="浏览程序…",Left=313,Top=159,Width=125,Height=33};
  var last=new Button{Text="添加上个应用",Left=313,Top=203,Width=125,Height=33,Enabled=previous!=null};
  var add=new Button{Text="添加",Left=313,Top=280,Width=125,Height=33};
  var save=new Button{Text="保存",Left=333,Top=371,Width=105,Height=35,FlatStyle=FlatStyle.Flat,BackColor=Editor.orange,ForeColor=Color.White};
  var cancel=new Button{Text="取消",Left=216,Top=371,Width=105,Height=35,DialogResult=DialogResult.Cancel};
  f.Controls.AddRange(new Control[]{full,hint,heading,tip,list,remove,browse,last,input,add,note,cancel,save});
  f.CancelButton=cancel;cancel.Click+=(s,e)=>f.Close();
  list.SelectedIndexChanged+=(s,e)=>remove.Enabled=list.SelectedIndex>=0;
  remove.Click+=(s,e)=>{if(list.SelectedIndex>=0)list.Items.RemoveAt(list.SelectedIndex);};
  Action<string> append=raw=>{
   var name=PausePolicy.Normalize(raw);
   var existing=list.Items.Cast<string>().FirstOrDefault(x=>String.Equals(name,x,StringComparison.OrdinalIgnoreCase));
   if(existing==null)list.Items.Add(name);
   list.SelectedItem=existing??name;input.Clear();note.ForeColor=Color.DimGray;
   note.Text=existing==null?"已添加 "+name+"，保存后生效。":name+" 已在名单中。";
  };
  add.Click+=(s,e)=>{try{append(input.Text);}catch(Exception ex){note.ForeColor=Color.Firebrick;note.Text=ex.Message;}};
  input.KeyDown+=(s,e)=>{if(e.KeyCode==Keys.Enter){e.SuppressKeyPress=true;add.PerformClick();}};
  last.Click+=(s,e)=>{if(previous!=null)append(previous);};
  browse.Click+=(s,e)=>{
   using(var dlg=new OpenFileDialog{Title="选择要排除的程序",Filter="应用程序 (*.exe)|*.exe",Multiselect=true}){
    if(dlg.ShowDialog(f)==DialogResult.OK)foreach(var name in dlg.SafeFileNames)append(name);
   }
  };
  save.Click+=(s,e)=>{
   try{
    if(!String.IsNullOrWhiteSpace(input.Text))append(input.Text);
    data.IgnoreFullScreen=full.Checked;data.Exclude=PausePolicy.Names(list.Items.Cast<string>(),false);
    Commit(data,expected);UpdateContext();f.Close();
   }catch(Exception ex){note.ForeColor=Color.Firebrick;note.Text=ex.Message;}
  };
  f.ResumeLayout(true);f.Show();
 }
}
