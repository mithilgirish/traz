# Tells traz when this shell starts a coding agent, and when that ends, for
# `traz agents`. Made by `traz shell-hook powershell`.
if (-not $global:TrazShell -and (Test-Path -LiteralPath __TRAZ__) -and (Test-Path Function:\PSConsoleHostReadLine)) {
    $global:TrazShell = @{
        Bin = __TRAZ__
        Agents = '__AGENTS__'
        # An agent can have started this shell.
        Outer = $env:TRAZ_RUN
        Run = $null
        ReadLine = $function:PSConsoleHostReadLine
        Prompt = $function:prompt
        # Nobody waits for it, and it opens no window.
        Tell = {
            param($what, $more)
            try {
                $start = New-Object System.Diagnostics.ProcessStartInfo $global:TrazShell.Bin, "hook shell $what"
                $start.UseShellExecute = $false
                $start.CreateNoWindow = $true
                $start.WorkingDirectory = (Get-Location -PSProvider FileSystem).ProviderPath
                foreach ($name in $more.Keys) { $start.EnvironmentVariables[$name] = [string]$more[$name] }
                [System.Diagnostics.Process]::Start($start).Dispose()
            } catch {}
        }
        End = {
            param($code)
            & $global:TrazShell.Tell end @{ TRAZ_RUN = $global:TrazShell.Run; TRAZ_EXIT = $code }
            $global:TrazShell.Run = $null
            $env:TRAZ_RUN = $global:TrazShell.Outer
        }
    }

    function global:PSConsoleHostReadLine {
        # Something that came later can have replaced the prompt below.
        if ($global:TrazShell.Run) { & $global:TrazShell.End $global:LASTEXITCODE }
        $line = & $global:TrazShell.ReadLine
        if ($line -match $global:TrazShell.Agents) {
            $global:TrazShell.Run = $env:TRAZ_RUN = "$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())-$PID"
            & $global:TrazShell.Tell start @{ TRAZ_COMMAND = $line; TRAZ_SHELL_PID = $PID }
        }
        $line
    }

    function global:prompt {
        $worked, $code = $?, $global:LASTEXITCODE
        if ($global:TrazShell.Run) {
            # A command of PowerShell itself has no exit code.
            $exit = if ($worked) { 0 } elseif ($code) { $code } else { 1 }
            & $global:TrazShell.End $exit
        }
        # The prompt can want to show how the command ended.
        $global:LASTEXITCODE = $code
        if (-not $worked) { Write-Error '' -ErrorAction Ignore }
        & $global:TrazShell.Prompt
    }
}
