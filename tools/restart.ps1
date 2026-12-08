# Closes the running Barabashka, rebuilds it and starts it again (through Explorer, so that a packaged
# terminal does not redirect its files).
$root = Split-Path -Parent $PSScriptRoot
Add-Type -Namespace B -Name U -MemberDefinition '[DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c,string t); [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h,uint m,IntPtr w,IntPtr l);'
$h = [B.U]::FindWindowW('Barabashka.Main', 'Barabashka')
if ($h -ne [IntPtr]::Zero) {
    [void][B.U]::PostMessageW($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    Wait-Process barabashka -Timeout 10 -ErrorAction SilentlyContinue
}
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Push-Location -LiteralPath $root
cargo build --release
Pop-Location
if ($LASTEXITCODE -ne 0) { exit 1 }
explorer.exe "$root\target\release\barabashka.exe"
Start-Sleep -Seconds 3
Get-Process barabashka | Select-Object Id, @{n = 'PrivateMB'; e = { [math]::Round($_.PrivateMemorySize64 / 1MB, 2) } }
