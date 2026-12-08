# Builds Barabashka and installs it to %LocalAppData%\Programs\Barabashka, with autostart and the
# Explorer menu entry. Runs the commands through Explorer, so that a packaged terminal does not
# redirect the files and registry values.
$root = Split-Path -Parent $PSScriptRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Push-Location -LiteralPath $root
cargo build --release
Pop-Location
if ($LASTEXITCODE -ne 0) { exit 1 }
$script = Join-Path $root 'target\install.cmd'
"@echo off`r`nchcp 65001 >nul`r`nstart `"`" `"%~dp0release\barabashka.exe`" --install --autostart on --menu on`r`n" |
    Set-Content -LiteralPath $script -Encoding ascii -NoNewline
explorer.exe $script
