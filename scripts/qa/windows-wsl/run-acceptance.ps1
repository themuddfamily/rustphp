# WSL -> Windows Xdebug acceptance on a Windows runner (roadmap: CLI & test debugging).
# Admits the distribution's inbound connections to test executables, records the WSL
# version and networking, then runs the gated tests. Logs go to $env:WSL_ACCEPTANCE_LOGS.
param(
    [string]$Distribution = 'Ubuntu-24.04'
)
$ErrorActionPreference = 'Stop'
$logs = $env:WSL_ACCEPTANCE_LOGS
New-Item -ItemType Directory -Force -Path $logs | Out-Null
$scratch = Join-Path $env:RUNNER_TEMP 'rustphp-wsl-scratch'
New-Item -ItemType Directory -Force -Path $scratch | Out-Null

# What the runner provides.
$env:WSL_UTF8 = '1'
(wsl.exe --version 2>&1) | Out-File -Encoding utf8 (Join-Path $logs 'wsl-version.txt')
(wsl.exe --list --verbose 2>&1) | Out-File -Encoding utf8 (Join-Path $logs 'wsl-list.txt')
Get-Content (Join-Path $logs 'wsl-version.txt'), (Join-Path $logs 'wsl-list.txt')
Get-NetIPAddress -AddressFamily IPv4 | Format-Table InterfaceAlias, IPAddress, PrefixLength |
    Out-File -Encoding utf8 (Join-Path $logs 'windows-ipv4.txt')
Get-Content (Join-Path $logs 'windows-ipv4.txt')

# The firewall approval the desktop asks for interactively: admit inbound TCP from
# the private ranges WSL NAT uses (any program: the test executable name is hashed).
New-NetFirewallRule -DisplayName 'RustPHP WSL Xdebug acceptance' -Direction Inbound -Action Allow `
    -Protocol TCP -LocalPort 1024-65535 -RemoteAddress 172.16.0.0/12, 192.168.0.0/16, 10.0.0.0/8 `
    -Profile Any | Out-File -Encoding utf8 (Join-Path $logs 'firewall-rule.txt')
Get-NetFirewallProfile | Format-Table Name, Enabled, DefaultInboundAction |
    Out-File -Encoding utf8 -Append (Join-Path $logs 'firewall-rule.txt')
Get-Content (Join-Path $logs 'firewall-rule.txt')

$phar = Join-Path $env:RUNNER_TEMP 'phpunit.phar'
$ProgressPreference = 'SilentlyContinue'
Invoke-WebRequest -Uri 'https://phar.phpunit.de/phpunit-11.phar' -OutFile $phar

$env:RUSTPHP_WSL_ACCEPTANCE = '1'
$env:RUSTPHP_WSL_SCRATCH = $scratch
$env:RUSTPHP_WSL_DISTRIBUTION = $Distribution
$env:RUSTPHP_WSL_PHPUNIT_PHAR = $phar
$env:RUSTPHP_CONFIG_DIR = Join-Path $env:RUNNER_TEMP 'rustphp-wsl-config'
New-Item -ItemType Directory -Force -Path $env:RUSTPHP_CONFIG_DIR | Out-Null

$failed = 0
function Save-ProcessSnapshot([string]$Name) {
    Get-CimInstance Win32_Process |
        Where-Object { $_.Name -match 'wsl|php|rustphp|cargo|conhost|bash' } |
        Select-Object ProcessId, ParentProcessId, Name, CommandLine |
        Format-List | Out-File -Encoding utf8 -Width 4000 (Join-Path $logs $Name)
}
function Invoke-Gated([string]$Package, [string]$Filter, [string]$Log, [int]$Minutes = 15) {
    $path = Join-Path $logs $Log
    # stdin from NUL: the test and its wsl.exe children must not wait on the runner's stdin.
    $line = "cargo test --locked -p $Package --lib -- $Filter --nocapture --test-threads=1 < NUL > `"$path`" 2>&1"
    $process = Start-Process -FilePath 'cmd.exe' -ArgumentList '/c', $line -NoNewWindow -PassThru
    $handle = $process.Handle  # keep the handle so ExitCode stays readable
    if (-not $process.WaitForExit($Minutes * 60 * 1000)) {
        Write-Host "::error::$Package $Filter still running after $Minutes minutes"
        Save-ProcessSnapshot "$Log.hung-processes.txt"
        Get-Content (Join-Path $logs "$Log.hung-processes.txt")
        taskkill.exe /F /T /PID $process.Id | Out-Host
        $script:failed += 1
    } elseif ($process.ExitCode -ne 0) {
        $script:failed += 1
    }
    if (Test-Path $path) { Get-Content $path | Select-Object -Last 80 }
    # A gated test that returned early proves nothing: require one executed test.
    if (-not (Select-String -Path $path -Pattern 'test result: ok\. [1-9]' -Quiet)) {
        Write-Host "::error::$Package $Filter did not pass"
        $script:failed += 1
    }
    if (Select-String -Path $path -Pattern '^SKIP:' -Quiet) {
        Write-Host "::error::$Package $Filter skipped"
        $script:failed += 1
    }
}
# The distribution answers a plain command from this session (bounded: a hang here is a
# provisioning problem, not a product one).
$probe = Start-Process -FilePath 'cmd.exe' -PassThru -NoNewWindow -ArgumentList '/c',
    "wsl.exe --distribution $Distribution --exec php -v < NUL > `"$(Join-Path $logs 'wsl-php-probe.txt')`" 2>&1"
if (-not $probe.WaitForExit(120000)) {
    Write-Host '::error::wsl.exe --exec php -v did not return within 2 minutes'
    Save-ProcessSnapshot 'probe.hung-processes.txt'
    Get-Content (Join-Path $logs 'probe.hung-processes.txt')
    taskkill.exe /F /T /PID $probe.Id | Out-Host
    exit 1
}
Get-Content (Join-Path $logs 'wsl-php-probe.txt')
Invoke-Gated 'rustphp-ui' 'wsl_interpreter_debugs_a_script_and_a_phpunit_test_from_the_windows_host' 'ui-wsl-debug.log'
$env:RUSTPHP_WSL_COMPOSER_PHPUNIT = '1'
Invoke-Gated 'rustphp-ui' 'wsl_interpreter_debugs_a_composer_installed_phpunit_from_the_windows_host' 'ui-wsl-composer-debug.log' 20
if ($failed -ne 0) { exit 1 }
