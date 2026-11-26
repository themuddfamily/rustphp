# Dot-sourced by the Windows packaging scripts. Writes the packaged THIRD-PARTY-NOTICES.txt
# (the tracked notices plus the licence files shipped inside the PHP stubs archive) with
# packaging/update-notices.py and returns its path.
function Write-PackagedNotices {
    param(
        [Parameter(Mandatory)] [string] $Root,
        [string] $Out = (Join-Path $Root "packaging\generated\THIRD-PARTY-NOTICES.txt")
    )
    $Script = Join-Path $Root "packaging\update-notices.py"
    foreach ($Candidate in @(@("python3"), @("python"), @("py", "-3"))) {
        $Command = Get-Command $Candidate[0] -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $Command) { continue }
        $Arguments = @($Candidate | Select-Object -Skip 1) + @($Script, "--packaged", $Out)
        & $Command.Source @Arguments | Out-Null
        if ($LASTEXITCODE) { throw "packaging\update-notices.py failed ($LASTEXITCODE)" }
        return $Out
    }
    throw "Python 3 is required to write the packaged third-party notices (python3, python or py -3)."
}
