# companion.ps1 - PowerShell launcher for the relay-companion Rust binary (Windows).
#
# The same launcher as scripts/companion, for when Bash is missing or unusable. It finds a binary in
# this order and runs it with all arguments:
#   1. $env:RELAY_COMPANION_BIN (developer override)
#   2. a cached binary for this plugin version in the data dir (shared with scripts/companion)
#   3. the release asset for x86_64-pc-windows-msvc, verified against its .sha256, then cached
#   4. a local build with cargo (if cargo is installed), then cached
#
# Text with quotes, `$`, backticks or newlines must not go through the argument list (Windows
# PowerShell 5.1 does not escape `"` for native programs). Pipe it in with `--prompt-file -` as a
# plain single-quoted string, which may span several lines; every single-quote mark inside (the
# ASCII ' and the typographic U+2018 to U+201B, which PowerShell treats the same) is doubled:
#   '<task text>' | & "$env:CLAUDE_PLUGIN_ROOT\scripts\companion.ps1" task <flags> --prompt-file -
# The launcher saves piped text to a UTF-8 file and passes that file instead of `-`.
#
# Works in Windows PowerShell 5.1 and PowerShell 7: no `&&`, `??` or `?.`.

$ErrorActionPreference = 'Stop'
$Repo = 'limeflash/relay-cc'
$Root = Split-Path -Parent $PSScriptRoot
$Target = 'x86_64-pc-windows-msvc'

function Write-Err([string]$Message) {
    [Console]::Error.WriteLine("relay-companion: $Message")
}

# Slash commands and agents substitute the plugin root into the command text but may not export it;
# the binary reads prompts and the review schema from it.
if (-not $env:CLAUDE_PLUGIN_ROOT) { $env:CLAUDE_PLUGIN_ROOT = $Root }

# Windows PowerShell 5.1 (and PowerShell 7 before 7.3, or with $PSNativeCommandArgumentPassing set
# to Legacy) only wraps an argument containing a space in quotes: it neither escapes `"` inside nor
# doubles the backslashes before the closing quote, and it drops empty arguments. Do that here, by the
# rules the Rust standard library uses to split a Windows command line.
function ConvertTo-NativeArgument([string]$Arg) {
    if ($Arg -eq '') { return '""' }
    if ($Arg -notmatch '["\s]') { return $Arg }
    $escaped = [regex]::Replace($Arg, '(\\*)"', { param($m) ($m.Groups[1].Value * 2) + '\"' })
    if ($Arg -match '\s') { $escaped = [regex]::Replace($escaped, '(\\+)$', { param($m) $m.Groups[1].Value * 2 }) }
    return $escaped
}

function Invoke-Companion([string]$Bin) {
    # The binary writes UTF-8; PowerShell decodes a native program's output with the console code page
    # (an OEM one such as 866 or 437), which would garble every non-ASCII character.
    $encoding = [Console]::OutputEncoding
    try {
        try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }
        & $Bin @CompanionArgs
        $code = $LASTEXITCODE
    } finally {
        try { [Console]::OutputEncoding = $encoding } catch { }
    }
    exit $code
}

# Piped text (`--prompt-file -`) goes to a temporary UTF-8 file: piping a string to a native program
# in Windows PowerShell 5.1 re-encodes it with $OutputEncoding (ASCII by default).
$CompanionArgs = @($args)
$PromptFile = $null
$StdinAt = [Array]::IndexOf($CompanionArgs, '-')
if ($StdinAt -gt 0 -and $CompanionArgs[$StdinAt - 1] -eq '--prompt-file') {
    $lines = @($input)
    if ($lines.Count -gt 0) {
        $PromptFile = Join-Path ([IO.Path]::GetTempPath()) ("opencode-prompt-" + [Guid]::NewGuid().ToString('N') + '.txt')
        $text = (($lines | ForEach-Object { [string]$_ }) -join "`n") -replace "`r`n", "`n"
        [IO.File]::WriteAllText($PromptFile, $text, (New-Object System.Text.UTF8Encoding($false)))
        $CompanionArgs[$StdinAt] = $PromptFile
    }
}

# An `exit` inside this try still runs the finally, so the temp file goes on every exit path: a
# binary override, a version that cannot be read, a lock timeout, a failed install and a normal run.
try {
    $LegacyArguments = $PSVersionTable.PSVersion -lt [Version]'7.3'
    if (-not $LegacyArguments) {
        $mode = Get-Variable -Name PSNativeCommandArgumentPassing -ValueOnly -ErrorAction SilentlyContinue
        $LegacyArguments = "$mode" -eq 'Legacy'
    }
    if ($LegacyArguments) {
        $CompanionArgs = @($CompanionArgs | ForEach-Object { ConvertTo-NativeArgument ([string]$_) })
    }

    if ($env:RELAY_COMPANION_BIN) { Invoke-Companion $env:RELAY_COMPANION_BIN }
    # Its old name.
    if ($env:OPENCODE_COMPANION_BIN) { Invoke-Companion $env:OPENCODE_COMPANION_BIN }

    $Version = (Get-Content -Raw -LiteralPath (Join-Path $Root '.claude-plugin\plugin.json') | ConvertFrom-Json).version
    if (-not $Version) { Write-Err 'cannot read the plugin version from plugin.json'; exit 1 }

    # Same data dir as scripts/companion under Git Bash, so both launchers share one cached binary.
    $Data = $env:CLAUDE_PLUGIN_DATA
    if (-not $Data) {
        $cache = $env:XDG_CACHE_HOME
        if (-not $cache) { $cache = Join-Path $HOME '.cache' }
        $Data = Join-Path $cache 'relay-companion'
    }
    $BinDir = Join-Path (Join-Path $Data 'bin') $Version
    $Bin = Join-Path $BinDir 'relay-companion.exe'

    if (Test-Path -LiteralPath $Bin -PathType Leaf) { Invoke-Companion $Bin }

    New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

    # One installer at a time, the same lock directory as scripts/companion. The owner is written as
    # "win:<pid>": a Git Bash pid and a Windows pid are not comparable, so a lock this launcher cannot
    # check is taken over only once it is 30 minutes old; a lock with no pid for 30 seconds is taken
    # over too, as in the sh launcher.
    $Lock = Join-Path $BinDir '.install.lock'
    $Tmp = Join-Path $BinDir (".download-ps-" + $PID)
    $Part = Join-Path $BinDir (".build-ps-" + $PID)
    $waited = 0
    $ownerless = 0
    while ($true) {
        try {
            New-Item -ItemType Directory -Path $Lock -ErrorAction Stop | Out-Null
            break
        } catch {
            if (Test-Path -LiteralPath $Bin -PathType Leaf) { Invoke-Companion $Bin }
            $owner = ''
            $raw = Get-Content -Raw -LiteralPath (Join-Path $Lock 'pid') -ErrorAction SilentlyContinue
            if ($raw) { $owner = $raw.Trim() }
            $stale = $false
            if ($owner -match '^win:(\d+)$') {
                $ownerless = 0
                $stale = -not (Get-Process -Id ([int]$Matches[1]) -ErrorAction SilentlyContinue)
            } elseif ($owner) {
                $ownerless = 0
                $item = Get-Item -LiteralPath $Lock -Force -ErrorAction SilentlyContinue
                if (-not $item) { continue }
                $stale = ((Get-Date) - $item.LastWriteTime).TotalMinutes -ge 30
            } else {
                $ownerless++
                $stale = $ownerless -ge 30
            }
            if ($stale) {
                if (-not $owner) { $owner = 'a process that wrote no pid' }
                Write-Err "taking over an install lock left by $owner"
                Remove-Item -LiteralPath $Lock -Recurse -Force -ErrorAction SilentlyContinue
                continue
            }
            if ($waited -ge 1800) {
                Write-Err "another install holds $Lock for 30 minutes; remove it if no install is running"
                exit 1
            }
            Start-Sleep -Seconds 1
            $waited++
        }
    }
    Set-Content -LiteralPath (Join-Path $Lock 'pid') -Value "win:$PID" -Encoding Ascii

    function Remove-Install {
        # Only the installer that still owns the lock removes it.
        $owner = ''
        try { $owner = (Get-Content -Raw -LiteralPath (Join-Path $Lock 'pid') -ErrorAction Stop).Trim() } catch { }
        if ($owner -eq "win:$PID") { Remove-Item -LiteralPath $Lock -Recurse -Force -ErrorAction SilentlyContinue }
        Remove-Item -LiteralPath $Tmp, $Part -Recurse -Force -ErrorAction SilentlyContinue
    }

    function Install-FromRelease {
        $asset = "relay-companion-$Target.tar.gz"
        $base = "https://github.com/$Repo/releases/download/v$Version"
        Remove-Item -LiteralPath $Tmp -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Path $Tmp | Out-Null
        $archive = Join-Path $Tmp $asset
        $sumFile = "$archive.sha256"
        # Windows PowerShell 5.1 may default to TLS 1.0, which GitHub refuses.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $progress = $ProgressPreference
        $ProgressPreference = 'SilentlyContinue' # the progress bar makes 5.1 downloads many times slower
        try {
            try {
                Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $archive -TimeoutSec 300
            } catch { return $false }
            try {
                Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset.sha256" -OutFile $sumFile -TimeoutSec 60
            } catch { Write-Err 'release has no checksum; refusing it'; return $false }
        } finally { $ProgressPreference = $progress }
        $want = ((Get-Content -Raw -LiteralPath $sumFile).Trim() -split '\s+')[0].TrimStart('\').ToLowerInvariant()
        $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
        if ($want -ne $got) {
            Write-Err "checksum mismatch for $asset (want $want, got $got); refusing it"
            return $false
        }
        # tar.exe ships with Windows 10 1803 and later.
        $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
        if (-not (Test-Path -LiteralPath $tar)) { $tar = 'tar.exe' }
        & $tar -xzf $archive -C $Tmp
        if ($LASTEXITCODE -ne 0) { return $false }
        Move-Item -LiteralPath (Join-Path $Tmp 'relay-companion.exe') -Destination $Bin -Force
        return $true
    }

    function Install-FromSource {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { return $false }
        Write-Err "building relay-companion $Version from source (one time, about a minute)..."
        $manifest = Join-Path $Root 'companion\Cargo.toml'
        $targetDir = Join-Path $Data 'build'
        & cargo build --release --locked --quiet --bin relay-companion --manifest-path $manifest --target-dir $targetDir
        if ($LASTEXITCODE -ne 0) {
            & cargo build --release --quiet --bin relay-companion --manifest-path $manifest --target-dir $targetDir
            if ($LASTEXITCODE -ne 0) { return $false }
        }
        # Copy beside the target, then rename: an interrupted copy never leaves a half binary at $Bin.
        Copy-Item -LiteralPath (Join-Path $targetDir 'release\relay-companion.exe') -Destination $Part -Force
        Move-Item -LiteralPath $Part -Destination $Bin -Force
        return $true
    }

    $installed = $false
    try {
        # Another install may have finished between our first look and taking the lock.
        if (Test-Path -LiteralPath $Bin -PathType Leaf) {
            $installed = $true
        } elseif (Install-FromRelease) {
            $installed = $true
        } elseif (Install-FromSource) {
            $installed = $true
        }
    } finally {
        Remove-Install
    }

    if ($installed) { Invoke-Companion $Bin }

    Write-Err "no relay-companion binary for $Target (v$Version)."
    Write-Err 'Install Rust (https://rustup.rs) so the plugin can build it, or set RELAY_COMPANION_BIN.'
    exit 1
} finally {
    if ($PromptFile) { Remove-Item -LiteralPath $PromptFile -Force -ErrorAction SilentlyContinue }
}
