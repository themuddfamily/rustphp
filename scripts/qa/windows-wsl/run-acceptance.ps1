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
Invoke-WebRequest -Uri 'https://phar.phpunit.de/phpunit-11.phar' -OutFile $phar

$env:RUSTPHP_WSL_ACCEPTANCE = '1'
$env:RUSTPHP_WSL_SCRATCH = $scratch
$env:RUSTPHP_WSL_DISTRIBUTION = $Distribution
$env:RUSTPHP_WSL_PHPUNIT_PHAR = $phar
$env:RUSTPHP_CONFIG_DIR = Join-Path $env:RUNNER_TEMP 'rustphp-wsl-config'
New-Item -ItemType Directory -Force -Path $env:RUSTPHP_CONFIG_DIR | Out-Null

$failed = 0
function Invoke-Gated([string]$Package, [string]$Filter, [string]$Log) {
    $path = Join-Path $logs $Log
    cmd /c "cargo test --locked -p $Package --lib -- $Filter --nocapture --test-threads=1 > `"$path`" 2>&1"
    $code = $LASTEXITCODE
    Get-Content $path | Select-Object -Last 60
    if ($code -ne 0) { $script:failed += 1 }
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
Invoke-Gated 'rustphp-ui' 'wsl_interpreter_debugs_a_script_and_a_phpunit_test_from_the_windows_host' 'ui-wsl-debug.log'
if ($failed -ne 0) { exit 1 }
