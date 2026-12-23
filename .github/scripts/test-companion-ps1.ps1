# CI check for plugins/relay/scripts/companion.ps1 on Windows, run under both Windows PowerShell 5.1
# and PowerShell 7. Needs $env:ECHO_ARGS (the echo_args example binary).
$ErrorActionPreference = 'Stop'
$Launcher = Join-Path $PSScriptRoot '..\..\plugins\relay\scripts\companion.ps1'
$failures = 0
function Check([string]$What, $Got, $Want) {
    if ($Got -ceq $Want) { Write-Host "ok   $What" }
    else { Write-Host "FAIL $What`n  want: $Want`n  got:  $Got"; $script:failures++ }
}
Write-Host "PowerShell $($PSVersionTable.PSVersion)"

# 1. Arguments reach the binary exactly as given.
$env:RELAY_COMPANION_BIN = $env:ECHO_ARGS
$tricky = @('plain', 'a b', 'x"y', '"quoted"', 'C:\dir\', 'C:\dir with space\', '', '$HOME', 'back`tick', '100%', "it's", 'a\\"b', 'привет мир', 'tab	here')
# Windows PowerShell 5.1's ConvertFrom-Json emits a JSON array as one object: unroll it.
function Read-JsonArray($Lines) { @((($Lines | Out-String) | ConvertFrom-Json) | ForEach-Object { $_ }) }
$got = Read-JsonArray (& $Launcher @tricky)
Check 'argument count' $got.Count $tricky.Count
for ($i = 0; $i -lt $tricky.Count; $i++) { Check "argument [$($tricky[$i])]" ([string]$got[$i]) $tricky[$i] }

# 2. Text piped with --prompt-file - arrives intact through a file.
$text = @'
Fix the "parser": it reads $HOME and `pwd`,
then 100% of 'quoted' text \ backslash; привет
second line
'@
$out = $text | & $Launcher task --write --prompt-file -
$parsed = Read-JsonArray $out
Check 'prompt flags' (@($parsed)[0..2] -join ' ') 'task --write --prompt-file'
Check 'prompt text' ([string](@($parsed)[-1])) ('FILE:' + ($text -replace "`r`n", "`n"))
$tmpFile = [string](@($parsed)[3])
Check 'prompt file removed' (Test-Path -LiteralPath $tmpFile) $false

# 2b. Typographic single quotes end a PowerShell string too, so they are doubled like '.
$smart = 'it’’s ‘‘quoted’’ and ''plain'' $HOME `x'
$want = 'it' + [char]0x2019 + 's ' + [char]0x2018 + 'quoted' + [char]0x2019 + ' and ''plain'' $HOME ' + [char]0x60 + 'x'
$got = Read-JsonArray (& $Launcher $smart)
Check 'smart single quotes' ([string](@($got)[0])) $want

# 2c. A plain multi-line single-quoted string piped in: no here-string, so a line starting with '@
# cannot end it early; doubled quote marks arrive undoubled.
$text = 'first
''@ not the end
’’@ nor this
last'
$parsed = Read-JsonArray ($text | & $Launcher task --write --prompt-file -)
$want = 'first' + "`n" + [char]0x27 + '@ not the end' + "`n" + [char]0x2019 + '@ nor this' + "`n" + 'last'
Check 'smart quote prompt text' ([string](@($parsed)[-1])) ('FILE:' + $want)
Remove-Item Env:\RELAY_COMPANION_BIN

if (-not $env:RELEASED_VERSION) {
    Write-Host 'skip the download check: no release has this launcher''s assets yet'
} else {
    # 3. A released version is downloaded, verified and cached (plugin.json pinned to a released version).
    $plugin = Join-Path $env:RUNNER_TEMP ("plugin-ps-" + $PSVersionTable.PSVersion.Major)
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $plugin
    Copy-Item -Recurse (Join-Path $PSScriptRoot '..\..\plugins\relay') $plugin
    $manifest = Join-Path $plugin '.claude-plugin\plugin.json'
    (Get-Content -Raw $manifest) -replace '"version":\s*"[^"]*"', ('"version": "' + $env:RELEASED_VERSION + '"') | Set-Content -NoNewline -Encoding Ascii $manifest
    $env:CLAUDE_PLUGIN_DATA = Join-Path $env:RUNNER_TEMP ("data-ps-" + $PSVersionTable.PSVersion.Major)
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $env:CLAUDE_PLUGIN_DATA
    $help = (& (Join-Path $plugin 'scripts\companion.ps1') help) -join "`n"
    Check 'downloaded binary runs' ($help -match 'adversarial-review') $true
    $binDir = Join-Path $env:CLAUDE_PLUGIN_DATA "bin\$env:RELEASED_VERSION"
    Check 'cached exe' (Test-Path (Join-Path $binDir 'relay-companion.exe')) $true
    Check 'not built' (Test-Path (Join-Path $env:CLAUDE_PLUGIN_DATA 'build')) $false
    Check 'nothing left behind' (@(Get-ChildItem -Force $binDir | Where-Object { $_.Name -like '.*' }).Count) 0
    $help = (& (Join-Path $plugin 'scripts\companion.ps1') help) -join "`n"
    Check 'second run from cache' ($help -match 'adversarial-review') $true
}

if ($failures -gt 0) { Write-Host "$failures check(s) failed"; exit 1 }
Write-Host 'all launcher checks passed'
