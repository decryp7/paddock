# winwatch.ps1 <old program path> <label>: what the update proof needs to see about the old and new program and their setup.
# Read only: it lists, it never stops or changes anything.
param([string]$Old, [string]$Label)
$ErrorActionPreference = 'Continue'
"[$Label] processes (pid ppid name path | command line | started):"
Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'setup|installer|nsis|nsu|paddock|shell-demo|uninstall' } | ForEach-Object {
  '  {0} {1} {2} {3} | {4} | {5}' -f $_.ProcessId, $_.ParentProcessId, $_.Name, $_.ExecutablePath, $_.CommandLine, $_.CreationDate
}
"[$Label] is the old program file held open (an exclusive open of $Old):"
try { $s = [IO.File]::Open($Old, 'Open', 'ReadWrite', 'None'); $s.Close(); '  not held: it can be opened for writing' }
catch { '  HELD or protected: ' + $_.Exception.Message }
"[$Label] windows of the setup and of the programs, with the texts of their controls:"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$ids = @(Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'installer|setup|paddock|shell-demo' } | ForEach-Object { $_.ProcessId })
$root = [Windows.Automation.AutomationElement]::RootElement
$wins = $root.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition)
foreach ($w in $wins) {
  $p = $w.Current.ProcessId
  if ($ids -notcontains $p) { continue }
  '  window pid {0} class {1} title "{2}"' -f $p, $w.Current.ClassName, $w.Current.Name
  $kids = $w.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
  $n = 0
  foreach ($k in $kids) {
    $t = $k.Current.Name
    if ([string]::IsNullOrWhiteSpace($t)) { continue }
    '    {0}: {1}' -f $k.Current.ControlType.ProgrammaticName, ($t -replace "\s+", ' ')
    if (++$n -ge 25) { '    ...'; break }
  }
}
