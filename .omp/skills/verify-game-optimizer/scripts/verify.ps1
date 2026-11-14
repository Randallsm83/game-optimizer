#Requires -Version 7
<#
Windows-side harness for the verify-game-optimizer skill.
  pwsh -NoProfile -File verify.ps1 -Action launch|doctor|drive|cleanup [-Journey <name>|all] [-Repo D:\game-optimizer] [-GameProfile "Elden Ring"]
Read-only / dry-run journeys only. Nothing here calls set-profile, delete-profile, reset-profile,
remove-application, rtss set, ls set, backup restore/import without --dry-run, or optimize without --dry-run.
#>
param(
    [Parameter(Mandatory)][ValidateSet('launch', 'doctor', 'drive', 'cleanup')][string]$Action,
    [ValidateSet('gpu', 'profiles', 'optimize-dry', 'optimize-dry-ai', 'backup', 'tools', 'all')][string]$Journey = 'optimize-dry',
    [string]$Repo = 'D:\game-optimizer',
    [string]$GameProfile = 'Elden Ring',
    [ValidateRange(41600, 41699)][int]$ProxyPort = 41611
)
$ErrorActionPreference = 'Stop'
$Root = Join-Path $env:TEMP 'verify-game-optimizer'
$Scratch = Join-Path $Root 'scratch'
$Runs = Join-Path $Root 'runs'
$BuildFile = Join-Path $Root 'build.json'
$PreFile = Join-Path $Root 'prestate.json'
$ProxyPidFile = Join-Path $Scratch 'proxy.pid'
$Exe = Join-Path $Repo 'target\release\game_optimizer.exe'
$AppLocal = Join-Path $env:LOCALAPPDATA 'game-optimizer'
$RealConfig = Join-Path ($env:XDG_CONFIG_HOME ? $env:XDG_CONFIG_HOME : (Join-Path $HOME '.config')) 'game-optimizer\config.toml'
$RealCache = Join-Path ($env:XDG_CACHE_HOME ? $env:XDG_CACHE_HOME : (Join-Path $HOME '.cache')) 'game-optimizer'
$Utf8 = [Text.UTF8Encoding]::new($false)

function Write-Lf([string]$Path, [string]$Text) { [IO.File]::WriteAllText($Path, $Text.Replace("`r`n", "`n"), $Utf8) }
function Get-Sha([string]$Path) { try { (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLower() } catch { 'unreadable' } }
function Get-HeadCommit { (git -C $Repo rev-parse HEAD).Trim() }

# RTSS install dirs, from the app's own candidate list plus the Unwinder registry key (whose InstallPath names RTSS.exe itself).
function Get-RtssDirs {
    $dirs = @('C:\Program Files (x86)\RivaTuner Statistics Server', 'C:\Program Files\RivaTuner Statistics Server', 'C:\Program Files (x86)\MSI Afterburner\RTSS')
    foreach ($k in 'HKLM:\SOFTWARE\WOW6432Node\Unwinder\RTSS', 'HKLM:\SOFTWARE\Unwinder\RTSS') {
        $ip = (Get-ItemProperty -LiteralPath $k -ErrorAction SilentlyContinue).InstallPath
        if ($ip) { $dirs += (Test-Path -LiteralPath $ip -PathType Leaf) ? (Split-Path -Parent $ip) : $ip }
    }
    $dirs | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'RTSS.exe') } | Sort-Object -Unique
}

# Every place a driver/RTSS/LS/backup/config write could land. Compared before vs after each journey.
function Get-Fingerprint {
    $fp = [ordered]@{}
    $drs = 'C:\ProgramData\NVIDIA Corporation\Drs'
    foreach ($n in 'nvdrsdb0.bin', 'nvdrsdb1.bin', 'nvdrssel.bin') {
        $p = Join-Path $drs $n
        $fp["drs:$n"] = (Test-Path -LiteralPath $p) ? ('{0}|{1}|{2}' -f (Get-Item -LiteralPath $p).Length, (Get-Item -LiteralPath $p).LastWriteTimeUtc.ToString('o'), (Get-Sha $p)) : 'absent'
    }
    $fp['config:real'] = (Test-Path -LiteralPath $RealConfig) ? (Get-Sha $RealConfig) : 'absent'
    $fp['cache:real'] = (Test-Path -LiteralPath $RealCache) ? 'present' : 'absent'
    $bk = Join-Path $AppLocal 'backups'
    $fp['backups'] = (Test-Path -LiteralPath $bk) ? ((Get-ChildItem -LiteralPath $bk -File -Recurse | Sort-Object FullName | ForEach-Object { "$($_.Name)=$(Get-Sha $_.FullName)" }) -join ';') : 'absent'
    $ls = Join-Path $env:LOCALAPPDATA 'Lossless Scaling\Settings.xml'
    $fp['ls:Settings.xml'] = (Test-Path -LiteralPath $ls) ? (Get-Sha $ls) : 'absent'
    foreach ($r in @(Get-RtssDirs)) {
        $fp["rtss:$r"] = ((Get-ChildItem -LiteralPath $r -Filter *.cfg -File -Recurse | Sort-Object FullName | ForEach-Object { "$($_.Name)=$(Get-Sha $_.FullName)" }) -join ';')
    }
    $fp
}

function Start-Proxy([string]$Log) {
    # Refusing HTTP proxy: logs each request line (CONNECT host:443) and answers 403, so nothing leaves the box.
    $ready = Join-Path $Scratch 'proxy.ready'
    Remove-Item -LiteralPath $ready -ErrorAction SilentlyContinue
    New-Item -ItemType File -Force -Path $Log | Out-Null
    $job = Start-Job -ArgumentList $ProxyPort, $Log, $ready, $ProxyPidFile -ScriptBlock {
        param($port, $log, $ready, $pidFile)
        Set-Content -LiteralPath $pidFile -Value $PID
        $l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $port)
        $l.Start()
        Set-Content -LiteralPath $ready -Value 'ready'
        $deny = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 403 Forbidden`r`nContent-Length: 0`r`nConnection: close`r`n`r`n")
        while ($true) {
            # Poll instead of blocking in AcceptTcpClient so the job can be stopped promptly.
            if (-not $l.Pending()) { Start-Sleep -Milliseconds 100; continue }
            $c = $l.AcceptTcpClient()
            try {
                $s = $c.GetStream(); $s.ReadTimeout = 5000
                $rd = [IO.StreamReader]::new($s, [Text.Encoding]::ASCII)
                $line = $rd.ReadLine()
                while ($true) { $h = $rd.ReadLine(); if ($null -eq $h -or $h -eq '') { break } }
                Add-Content -LiteralPath $log -Value ("{0} {1}" -f (Get-Date).ToUniversalTime().ToString('o'), $line)
                $s.Write($deny, 0, $deny.Length)
            } catch { } finally { $c.Close() }
        }
    }
    $deadline = (Get-Date).AddSeconds(20)
    while (-not (Test-Path -LiteralPath $ready)) {
        if ((Get-Date) -gt $deadline -or $job.State -eq 'Failed') { throw "proxy on 127.0.0.1:$ProxyPort did not start: $(Receive-Job $job 2>&1)" }
        Start-Sleep -Milliseconds 200
    }
    $job
}

function Stop-Proxy($Job) {
    if ($Job) { try { Stop-Job $Job; Remove-Job $Job -Force } catch { } }
    # Fallback for a proxy left by an interrupted run: kill only the PID this harness recorded.
    if (Test-Path -LiteralPath $ProxyPidFile) {
        $p = Get-Process -Id ([int](Get-Content -LiteralPath $ProxyPidFile)) -ErrorAction SilentlyContinue
        if ($p -and $p.ProcessName -eq 'pwsh') { Stop-Process -Id $p.Id -Force }
        Remove-Item -LiteralPath $ProxyPidFile -Force
    }
}

$script:Step = 0
function Invoke-App([string]$RunDir, [string]$Label, [string[]]$Argv, [hashtable]$ExtraEnv = @{}) {
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
    foreach ($a in $Argv) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.UseShellExecute = $false
    $psi.StandardOutputEncoding = $Utf8; $psi.StandardErrorEncoding = $Utf8
    $psi.WorkingDirectory = $RunDir
    # Isolate the app from the user's config (API key), cache and any LLM gateway; route all HTTP through the refusing proxy.
    $psi.Environment['XDG_CONFIG_HOME'] = Join-Path $Scratch 'config'
    $psi.Environment['XDG_CACHE_HOME'] = Join-Path $Scratch 'cache'
    $psi.Environment['XDG_DATA_HOME'] = Join-Path $Scratch 'data'
    foreach ($k in 'ANTHROPIC_API_KEY', 'CAVE_GATEWAY_URL', 'NO_PROXY', 'no_proxy', 'RUST_LOG') { [void]$psi.Environment.Remove($k) }
    foreach ($k in 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy') { $psi.Environment[$k] = "http://127.0.0.1:$ProxyPort" }
    foreach ($k in $ExtraEnv.Keys) { $psi.Environment[$k] = $ExtraEnv[$k] }
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync(); $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit(180000)) { $p.Kill($true); $p.WaitForExit() }
    $script:Step++
    $file = Join-Path $RunDir ('{0:d2}-{1}.txt' -f $script:Step, $Label)
    $envNote = ($ExtraEnv.Keys | ForEach-Object { "$_=<set by harness>" }) -join ' '
    Write-Lf $file ("$ game_optimizer.exe {0}`nextra-env: {1}`nexit: {2}`n--- stdout ---`n{3}`n--- stderr ---`n{4}`n" -f (($Argv | ForEach-Object { ($_ -match '\s') ? "`"$_`"" : $_ }) -join ' '), $envNote, $p.ExitCode, $out.Result, $err.Result)
    [pscustomobject]@{ Exit = $p.ExitCode; Out = $out.Result; Err = $err.Result; File = $file }
}

function Test-Json([string]$Text) { try { $null = $Text | ConvertFrom-Json -Depth 50; $true } catch { $false } }
# get-profile --json prints settings from a HashMap, so key order varies between runs; compare with keys sorted.
function Get-CanonJson([string]$Text) {
    function Sort-Node($n) {
        if ($n -is [Collections.IDictionary]) { $o = [ordered]@{}; foreach ($k in ($n.Keys | Sort-Object)) { $o[$k] = Sort-Node $n[$k] }; return $o }
        if ($n -is [Collections.IList]) { return , @($n | ForEach-Object { Sort-Node $_ }) }
        $n
    }
    try { Sort-Node ($Text | ConvertFrom-Json -AsHashtable -Depth 50) | ConvertTo-Json -Depth 50 -Compress } catch { "unparseable:$Text" }
}

function Invoke-Journey([string]$Name) {
    $script:Step = 0
    $run = Join-Path $Runs ('{0}-{1}' -f (Get-Date -Format 'yyyyMMdd-HHmmss'), $Name)
    New-Item -ItemType Directory -Force -Path $run | Out-Null
    $checks = [Collections.Generic.List[object]]::new()
    function Check([string]$what, [bool]$ok, [string]$detail = '') { $checks.Add([pscustomobject]@{ check = $what; ok = $ok; detail = $detail }) }
    $proxyLog = Join-Path $run 'proxy.log'
    $before = Get-Fingerprint
    $job = Start-Proxy $proxyLog
    try {
        switch ($Name) {
            'gpu' {
                $r = Invoke-App $run 'detect-gpu' @('--json', 'detect-gpu')
                Check 'detect-gpu exit 0 with NVIDIA JSON' ($r.Exit -eq 0 -and (Test-Json $r.Out) -and $r.Out -match 'NVIDIA') $r.File
                $r = Invoke-App $run 'list-gpus' @('--json', 'list-gpus')
                Check 'list-gpus exit 0 with JSON' ($r.Exit -eq 0 -and (Test-Json $r.Out)) $r.File
            }
            'profiles' {
                $r = Invoke-App $run 'list-profiles' @('--json', 'list-profiles')
                Check 'list-profiles exit 0 with JSON' ($r.Exit -eq 0 -and (Test-Json $r.Out)) $r.File
                $r = Invoke-App $run 'list-profiles-all-filter' @('--json', 'list-profiles', '--all', '--filter', $GameProfile)
                Check "list-profiles --all --filter lists '$GameProfile'" ($r.Exit -eq 0 -and $r.Out.Contains($GameProfile)) $r.File
                $r = Invoke-App $run 'get-profile' @('--json', 'get-profile', $GameProfile)
                Check "get-profile '$GameProfile' exit 0 with JSON" ($r.Exit -eq 0 -and (Test-Json $r.Out) -and $r.Out.Contains($GameProfile)) $r.File
            }
            'optimize-dry' {
                $pre = Invoke-App $run 'get-profile-before' @('--json', 'get-profile', $GameProfile)
                $r = Invoke-App $run 'optimize-quick-dry-run' @('optimize', $GameProfile, '--quick', '--dry-run', '--fps', '144')
                Check 'optimize --quick --dry-run exit 0 and prints dry-run notice' ($r.Exit -eq 0 -and $r.Out.Contains('Dry-run mode - no changes applied.') -and $r.Out.Contains('NVIDIA Driver Settings')) $r.File
                $j = Invoke-App $run 'optimize-quick-dry-run-json' @('--json', 'optimize', $GameProfile, '--quick', '--dry-run', '--fps', '144')
                Check 'optimize --json --quick --dry-run exit 0 with driver_settings JSON' ($j.Exit -eq 0 -and (Test-Json $j.Out) -and $j.Out.Contains('driver_settings')) $j.File
                $post = Invoke-App $run 'get-profile-after' @('--json', 'get-profile', $GameProfile)
                Check 'get-profile identical before and after (driver profile untouched)' ($pre.Exit -eq 0 -and (Get-CanonJson $pre.Out) -eq (Get-CanonJson $post.Out)) "$($pre.File) vs $($post.File)"
            }
            'optimize-dry-ai' {
                # Start from an empty scratch cache so a cached benchmark hit from an earlier run cannot hide network calls.
                $cache = Join-Path $Scratch 'cache\game-optimizer'
                if (Test-Path -LiteralPath $cache) { Remove-Item -LiteralPath $cache -Recurse -Force }
                $pre = Invoke-App $run 'get-profile-before' @('--json', 'get-profile', $GameProfile)
                # Dummy key only forces the AI branch; the refusing proxy guarantees no request reaches Anthropic.
                $r = Invoke-App $run 'optimize-ai-dry-run' @('optimize', $GameProfile, '--dry-run', '--fps', '144') @{ ANTHROPIC_API_KEY = 'verify-dummy-not-a-key' }
                $log = Get-Content -LiteralPath $proxyLog -Raw
                Check 'AI dry-run reaches the network before previewing (PCGamingWiki CONNECT seen)' ($log -match 'CONNECT www\.pcgamingwiki\.com:443') $proxyLog
                Check 'AI dry-run calls the LLM before previewing (api.anthropic.com CONNECT seen)' ($log -match 'CONNECT api\.anthropic\.com:443') $proxyLog
                Check 'AI dry-run fails without the LLM and never prints a preview' ($r.Exit -ne 0 -and -not $r.Out.Contains('Dry-run mode - no changes applied.')) $r.File
                $post = Invoke-App $run 'get-profile-after' @('--json', 'get-profile', $GameProfile)
                Check 'get-profile identical before and after' ($pre.Exit -eq 0 -and (Get-CanonJson $pre.Out) -eq (Get-CanonJson $post.Out)) "$($pre.File) vs $($post.File)"
                # Dry-run is not side-effect free: the benchmark search caches its (empty) result before the preview.
                $cached = @(Get-ChildItem -LiteralPath $cache -File -ErrorAction SilentlyContinue)
                $cached | Copy-Item -Destination $run
                Write-Lf (Join-Path $run 'scratch-cache.txt') ("cache dir: {0}`n{1}`n" -f $cache, (($cached | ForEach-Object Name) -join "`n"))
                Check 'AI dry-run writes the benchmark cache under XDG_CACHE_HOME' ($cached.Count -gt 0) (($cached | ForEach-Object Name) -join ', ')
            }
            'backup' {
                $l1 = Invoke-App $run 'backup-list-before' @('--json', 'backup', 'list')
                Check 'backup list exit 0' ($l1.Exit -eq 0) $l1.File
                $export = Join-Path $run 'export.json'
                $r = Invoke-App $run 'backup-export' @('backup', 'export', $GameProfile, '--output', $export)
                Check 'backup export writes a GameProfile file inside the run dir' ($r.Exit -eq 0 -and (Test-Path -LiteralPath $export) -and (Test-Json (Get-Content -LiteralPath $export -Raw))) $r.File
                $r = Invoke-App $run 'backup-import-dry-run' @('backup', 'import', $export, '--dry-run')
                Check 'backup import --dry-run exit 0 and prints dry-run notice' ($r.Exit -eq 0 -and $r.Out.Contains('Dry-run mode - no changes applied.') -and $r.Out.Contains($GameProfile)) $r.File
                $l2 = Invoke-App $run 'backup-list-after' @('--json', 'backup', 'list')
                Check 'backup list unchanged' ($l2.Exit -eq 0 -and $l1.Out -eq $l2.Out) "$($l1.File) vs $($l2.File)"
            }
            'tools' {
                $r = Invoke-App $run 'rtss-status' @('--json', 'rtss', 'status')
                Check 'rtss status exit 0 with JSON' ($r.Exit -eq 0 -and (Test-Json $r.Out)) $r.File
                $cfgs = @(Get-RtssDirs | ForEach-Object { Get-ChildItem -LiteralPath (Join-Path $_ 'Profiles') -Filter *.cfg -File -ErrorAction SilentlyContinue })
                $r = Invoke-App $run 'rtss-list' @('--json', 'rtss', 'list')
                $listed = (Test-Json $r.Out) ? @($r.Out | ConvertFrom-Json -Depth 20).Count : -1
                Check 'rtss list returns the profiles in the RTSS Profiles dir' ($r.Exit -eq 0 -and ($cfgs.Count -eq 0 -or $listed -gt 0)) "listed=$listed cfg-files=$($cfgs.Count) in $((Get-RtssDirs) -join ', ')\Profiles"
                $r = Invoke-App $run 'ls-status' @('--json', 'ls', 'status')
                Check 'ls status exit 0 with JSON' ($r.Exit -eq 0 -and (Test-Json $r.Out)) $r.File
                $r = Invoke-App $run 'ls-list' @('--json', 'ls', 'list')
                Check 'ls list exit 0 with JSON' ($r.Exit -eq 0 -and (Test-Json $r.Out)) $r.File
                $r = Invoke-App $run 'ls-calc' @('ls', 'calc', '--target', '240', '--native', '80')
                Check 'ls calc exit 0' ($r.Exit -eq 0 -and $r.Out.Trim().Length -gt 0) $r.File
            }
        }
    } finally { Stop-Proxy $job }
    $after = Get-Fingerprint
    $diff = @($before.Keys + $after.Keys | Sort-Object -Unique | Where-Object { $before[$_] -ne $after[$_] })
    $allowed = @()
    # backup commands create an empty %LOCALAPPDATA%\game-optimizer\backups on first use; cleanup removes it if this run created it.
    if ($Name -eq 'backup' -and $before['backups'] -eq 'absent' -and $after['backups'] -eq '') { $allowed = @('backups') }
    $unexpected = @($diff | Where-Object { $_ -notin $allowed })
    Check 'no driver/RTSS/LS/backup/config change (fingerprint)' ($unexpected.Count -eq 0) (($diff | ForEach-Object { "$_ : $($before[$_]) -> $($after[$_])" }) -join ' || ')
    if ($Name -ne 'optimize-dry-ai') {
        $n = @(Get-Content -LiteralPath $proxyLog | Where-Object { $_ }).Count
        Check 'no network attempts (proxy log empty)' ($n -eq 0) "$n request(s) in $proxyLog"
    }
    Write-Lf (Join-Path $run 'fingerprint-before.json') ($before | ConvertTo-Json)
    Write-Lf (Join-Path $run 'fingerprint-after.json') ($after | ConvertTo-Json)
    if (Test-Path $BuildFile) { Copy-Item -LiteralPath $BuildFile -Destination (Join-Path $run 'build.json') }
    $pass = -not ($checks | Where-Object { -not $_.ok })
    Write-Lf (Join-Path $run 'verdict.json') ([ordered]@{ journey = $Name; profile = $GameProfile; pass = [bool]$pass; checks = $checks } | ConvertTo-Json -Depth 5)
    foreach ($c in $checks) { '{0} {1}  [{2}]' -f ($c.ok ? 'PASS' : 'FAIL'), $c.check, $c.detail }
    "journey $Name -> $(($pass) ? 'PASS' : 'FAIL')  evidence: $run"
    [bool]$pass
}

switch ($Action) {
    'launch' {
        New-Item -ItemType Directory -Force -Path $Root, $Runs, (Join-Path $Scratch 'config'), (Join-Path $Scratch 'cache'), (Join-Path $Scratch 'data') | Out-Null
        if (-not (Test-Path $PreFile)) {
            Write-Lf $PreFile (@{ appLocalExisted = (Test-Path -LiteralPath $AppLocal) } | ConvertTo-Json)
        }
        # rustup's cargo/rustc proxies are symlinks that ssh sessions cannot traverse (os error 448); call the toolchain binaries directly.
        $env:RUSTC = (rustup which --toolchain stable rustc).Trim()
        Push-Location $Repo
        try { rustup run stable cargo build --release --locked; if ($LASTEXITCODE) { throw "cargo build failed ($LASTEXITCODE)" } } finally { Pop-Location }
        $build = [ordered]@{ commit = Get-HeadCommit; dirty = @(git -C $Repo status --porcelain); exe = $Exe; exeSha256 = (Get-Sha $Exe); builtUtc = (Get-Item $Exe).LastWriteTimeUtc.ToString('o') }
        Write-Lf $BuildFile ($build | ConvertTo-Json)
        "READY exe=$Exe commit=$($build.commit)"
    }
    'doctor' {
        $bad = 0
        function D([string]$what, [bool]$ok, [string]$detail = '') { '{0} {1} {2}' -f ($ok ? 'OK  ' : 'FAIL'), $what, $detail; if (-not $ok) { $script:bad++ } }
        $head = Get-HeadCommit
        D 'exe built' (Test-Path $Exe) $Exe
        $b = (Test-Path $BuildFile) ? (Get-Content $BuildFile -Raw | ConvertFrom-Json) : $null
        D 'build.json matches repo HEAD' ($b -and $b.commit -eq $head) "head=$head built=$($b.commit)"
        D 'exe unchanged since launch' ($b -and (Get-Sha $Exe) -eq $b.exeSha256)
        $v = & $Exe --version 2>&1; D 'exe runs' ($LASTEXITCODE -eq 0) "$v"
        $g = & $Exe --json detect-gpu 2>&1 | Out-String; D 'NVAPI reachable (detect-gpu)' ($LASTEXITCODE -eq 0 -and $g -match 'NVIDIA') (($g | ConvertFrom-Json -ErrorAction SilentlyContinue).name)
        D 'DRS store present' (Test-Path 'C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin')
        $busy = Get-NetTCPConnection -State Listen -LocalPort $ProxyPort -ErrorAction SilentlyContinue
        D "proxy port $ProxyPort free" (-not $busy) ($busy ? "owned by pid $($busy[0].OwningProcess)" : '')
        D 'scratch dirs present (launch ran)' (Test-Path (Join-Path $Scratch 'config'))
        if ($bad) { "DOCTOR: $bad problem(s)"; exit 1 } else { 'DOCTOR: healthy' }
    }
    'drive' {
        if (-not (Test-Path $Exe) -or -not (Test-Path (Join-Path $Scratch 'config'))) { throw 'run -Action launch first' }
        $names = ($Journey -eq 'all') ? @('gpu', 'profiles', 'optimize-dry', 'optimize-dry-ai', 'backup', 'tools') : @($Journey)
        $failed = 0
        foreach ($n in $names) { $out = Invoke-Journey $n; $out | Select-Object -SkipLast 1; if (-not $out[-1]) { $failed++ } }
        if ($failed) { exit 1 }
    }
    'cleanup' {
        Stop-Proxy $null
        if (Test-Path $PreFile) {
            $pre = Get-Content $PreFile -Raw | ConvertFrom-Json
            if (-not $pre.appLocalExisted -and (Test-Path -LiteralPath $AppLocal)) {
                if (@(Get-ChildItem -LiteralPath $AppLocal -File -Recurse).Count -eq 0) { Remove-Item -LiteralPath $AppLocal -Recurse -Force; "removed app-created $AppLocal (empty)" }
                else { "KEPT $AppLocal : it now holds files; inspect before deleting" }
            }
            Remove-Item -LiteralPath $PreFile -Force
        }
        foreach ($p in $Scratch, $BuildFile) { if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Recurse -Force } }
        "CLEAN. evidence kept: $Runs"
        Get-ChildItem -LiteralPath $Runs -Directory -ErrorAction SilentlyContinue | ForEach-Object { "  $($_.Name)" }
    }
}
