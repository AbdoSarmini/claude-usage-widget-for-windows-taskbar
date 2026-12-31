$ErrorActionPreference='Stop'
Add-Type @'
using System; using System.Text; using System.Threading; using System.Runtime.InteropServices;
public static class U {
 public struct R{public int l,t,r,b;} public struct P{public int x,y;}
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c,string t);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr p,IntPtr a,string c,string t);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out R r);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(P p);
 [DllImport("user32.dll")] public static extern void mouse_event(uint f,int x,int y,uint d,IntPtr e);
 [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h,uint m,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr m);
 [DllImport("user32.dll")] public static extern uint GetMenuState(IntPtr m,uint i,uint f);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr m,uint i,StringBuilder s,int n,uint f);
 [DllImport("user32.dll")] public static extern bool GetMenuItemRect(IntPtr w,IntPtr m,uint i,out R r);
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 public static IntPtr Bar(){return FindWindowW("Shell_TrayWnd",null);}
 public static IntPtr W(){return FindWindowExW(Bar(),IntPtr.Zero,"ClaudeUsageWidget",null);}
 public static R Rect(IntPtr h){R r;GetWindowRect(h,out r);return r;}
 public static void Mouse(uint f){mouse_event(f,0,0,0,IntPtr.Zero);Thread.Sleep(150);}
 public static void To(int x,int y){SetCursorPos(x,y);mouse_event(1,0,0,0,IntPtr.Zero);Thread.Sleep(150);}
 public static void Item(string name){
  for(int t=0;t<30;t++){ IntPtr h=IntPtr.Zero;
   while((h=FindWindowExW(IntPtr.Zero,h,"#32768",null))!=IntPtr.Zero){ if(!IsWindowVisible(h))continue;
    IntPtr m=SendMessageW(h,0x1E1,IntPtr.Zero,IntPtr.Zero);
    for(uint i=0;i<GetMenuItemCount(m);i++){ var s=new StringBuilder(200);GetMenuStringW(m,i,s,200,0x400);
     if(s.ToString()==name){ if((GetMenuState(m,i,0x400)&3)!=0 && GetMenuState(m,i,0x400)<256) throw new Exception(name+" is greyed");
      R r;GetMenuItemRect(IntPtr.Zero,m,i,out r);To((r.l+r.r)/2,(r.t+r.b)/2);Mouse(2);Mouse(4);Thread.Sleep(500);return;}}}
   Thread.Sleep(200);} throw new Exception("no menu item "+name);}
}
'@
[void][U]::SetProcessDPIAware()
if ([U]::Bar() -eq 0) { Start-Process explorer; Start-Sleep 10 }
if ([U]::Bar() -eq 0) { throw 'no taskbar on this runner' }
$exe=(Resolve-Path $args[0]).Path
function start-w { $script:p=Start-Process $exe -PassThru; Start-Sleep 5; if([U]::W() -eq 0){throw 'widget not on the taskbar'} }
function rect { [U]::Rect([U]::W()) }
function mid { $r=rect; [U]::To([int](($r.l+$r.r)/2),[int](($r.t+$r.b)/2)) }
function menu($n) { mid; [U]::Mouse(8); [U]::Mouse(16); Start-Sleep -m 500; [U]::Item('Customize'); [U]::Item($n) }
function drag([int]$dx,$cancel) { $r=rect; $x=[int](($r.l+$r.r)/2); $y=[int](($r.t+$r.b)/2); [U]::To($x,$y); [U]::Mouse(2)
  foreach($i in 1..10){[U]::To($x+[int]($dx*$i/10),$y)}; if($cancel){[U]::Mouse(8);[U]::Mouse(16)}; [U]::Mouse(4); Start-Sleep -m 1500 }
function check($what,$got,$want) { $ok=[math]::Abs($got-$want) -le $(if($what -like '*page*'){0}else{1}); Write-Host "::notice title=move::$(if($ok){'PASS'}else{'FAIL'}) $what got $got want $want"; if(!$ok){$script:bad=$true} }
function saved { (Get-ItemProperty HKCU:\Software\ClaudeUsageWidget -ErrorAction SilentlyContinue).TrayOffset }
start-w
$home0=(rect).l; $b=[U]::Rect([U]::Bar()); Write-Host "::notice title=bar::bar $($b.l),$($b.t),$($b.r),$($b.b) widget $home0"
drag -100; check 'drag without move mode does nothing' (rect).l $home0
menu 'Move widget'; drag -200; check 'drag left 200' (rect).l ($home0-200)
drag -50; check 'move mode ended after the drop' (rect).l ($home0-200)
check 'saved offset' (saved) 202
Stop-Process $p; Start-Sleep 2; start-w; check 'place kept after restart' (rect).l ($home0-200)
menu 'Move widget'; drag -80 $true; check 'right click cancels' (rect).l ($home0-200)
function pages { @(Get-Process msedge,chrome,firefox,iexplore -ErrorAction SilentlyContinue).Count }
$n=pages; menu 'Move widget'; drag -20 $true; Start-Sleep 4; check 'short cancelled drag opens no page' (pages) $n
check 'short drag cancelled' (rect).l ($home0-200)
menu 'Move widget'; drag -5000; check 'stops at the left edge' (rect).l $b.l
menu 'Move widget'; drag 5000; check 'stops at the tray' (rect).l ($home0+2)
menu 'Reset position'; Start-Sleep 1; check 'reset' (rect).l $home0
if ($null -ne (saved)) { Write-Host '::error::offset still saved'; $bad=$true }
$n=pages; mid; [U]::Mouse(2); [U]::Mouse(4); Start-Sleep 6; check 'a click opens the page (1 = yes)' ([int]((pages) -gt $n+1)) 1
if ([int]((pages) -gt $n+1) -ne 1) { $bad=$true }
if ($p.HasExited) { throw 'crashed' }
Stop-Process $p
if ($bad) { exit 1 }
