# Mide Aux Universal: arranque, reposo, panel abierto y fugas. Reinicia el programa cada vez.
# Uso: powershell -File scripts\measure.ps1 [-Exe ruta] [-Label nombre] [-Que todo|sonando|fugas]
#   todo: arranque, reposo y panel. sonando: con musica puesta por ti. fugas: 150 aperturas. Un minuto cada uno.
# No muevas el mouse sobre la barra de tareas mientras mide.
param([string]$Exe = "$PSScriptRoot\..\target\release\aux-universal.exe", [string]$Label = 'medicion', [ValidateSet('todo', 'sonando', 'fugas')][string]$Que = 'todo')
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class M {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetGuiResources(IntPtr p, int k);
}
'@
$none = [NullString]::Value; $zero = [IntPtr]::Zero
function Band { [M]::FindWindowEx([M]::FindWindow('Shell_TrayWnd', $none), $zero, 'AuxUniversalBand', $none) }
function Panel { [M]::FindWindow('AuxUniversalPanel', $none) }
function Click-Band { $l = [IntPtr](30 * 65536 + 100); $b = Band; [void][M]::PostMessage($b, 0x201, [IntPtr]1, $l); [void][M]::PostMessage($b, 0x202, $zero, $l) }
function Stop-App { Get-Process | Where-Object { $_.ProcessName -in 'aux-universal', 'Aux Universal', [IO.Path]::GetFileNameWithoutExtension($Exe) } | Stop-Process -Force; Start-Sleep -Milliseconds 400 }
function Median($v) { $s = @($v | Sort-Object); $s[[math]::Floor($s.Count / 2)] }
function Show($name, $v, $unit) { '{0,-34} mediana {1,8:N1} {2}   media {6:N1}  min {3:N1}  max {4:N1}  (n={5})' -f $name, (Median $v), $unit, ($v | Measure-Object -Minimum).Minimum, ($v | Measure-Object -Maximum).Maximum, @($v).Count, ($v | Measure-Object -Average).Average }
function Cpu($p, $times, $seconds) { 1..$times | ForEach-Object { $p.Refresh(); $a = $p.TotalProcessorTime; Start-Sleep -Milliseconds ($seconds * 1000); $p.Refresh(); ($p.TotalProcessorTime - $a).TotalMilliseconds / $seconds } }

"== $Label  $((Get-Item $Exe).Length) bytes"
if ($Que -eq 'todo') {
$start = foreach ($i in 0..5) {
    Stop-App
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process $Exe -PassThru
    while (-not [M]::IsWindowVisible((Band)) -and $sw.ElapsedMilliseconds -lt 9000) { Start-Sleep -Milliseconds 5 }
    $sw.ElapsedMilliseconds
}
Show 'Arranque hasta verse el widget' ($start | Select-Object -Skip 1) 'ms'
} else { Stop-App; $p = Start-Process $Exe -PassThru }
Start-Sleep 3
$rest = if ($Que -eq 'sonando') { 'sonando' } else { 'en reposo' }
if ($Que -ne 'fugas') {
Show "CPU $rest, panel cerrado" (Cpu $p 5 2) 'ms/s'
'{0,-34} {1:N1} MB privados, {2:N1} MB en uso, {3} hilos' -f 'Memoria en reposo', ($p.PrivateMemorySize64 / 1MB), ($p.WorkingSet64 / 1MB), $p.Threads.Count
Click-Band; Start-Sleep 1
if ([M]::IsWindowVisible((Panel))) { Show "CPU $rest, panel abierto" (Cpu $p 5 2) 'ms/s' } else { 'El panel no se abrio' }
$p.Refresh(); '{0,-34} {1:N1} MB privados' -f 'Memoria con el panel abierto', ($p.PrivateMemorySize64 / 1MB)
Click-Band; Start-Sleep -Milliseconds 500
}
if ($Que -eq 'sonando') { return }
$times = if ($Que -eq 'fugas') { 150 } else { 40 }
$seen = foreach ($i in 0..$times) {
    if ($i % ($times / 5) -eq 0) { $p.Refresh(); '{0,-34} {1:N1} MB, {2} handles, {3} GDI, {4} USER, {5} hilos' -f "Tras $i aperturas del panel", ($p.PrivateMemorySize64 / 1MB), $p.HandleCount, [M]::GetGuiResources($p.Handle, 0), [M]::GetGuiResources($p.Handle, 1), $p.Threads.Count }
    Click-Band; Start-Sleep -Milliseconds 80; Click-Band; Start-Sleep -Milliseconds 330
}
$seen
