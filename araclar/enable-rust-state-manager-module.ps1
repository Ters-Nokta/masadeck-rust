$ErrorActionPreference = 'Stop'
$main = Join-Path (Get-Location).Path 'rust\src\main.rs'
$module = Join-Path (Get-Location).Path 'rust\src\state_manager.rs'
if (-not (Test-Path -LiteralPath $main)) { throw 'Proje kokunde rust\src\main.rs bulunamadi.' }
if (-not (Test-Path -LiteralPath $module)) { throw 'rust\src\state_manager.rs bulunamadi; ZIP dogru klasore cikarilmamis olabilir.' }
$text = [System.IO.File]::ReadAllText($main)
if ($text -notmatch '(?m)^mod store;\s*$') { throw 'main.rs icinde beklenen `mod store;` satiri bulunamadi.' }
if ($text -match '(?m)^\s*(?:#\[allow\(dead_code\)\]\s*)?mod state_manager;\s*$') {
    Write-Host 'state_manager modulu zaten kayitli.' -ForegroundColor Yellow
} else {
    Copy-Item -LiteralPath $main -Destination ($main + '.before-state-manager.bak') -Force
    $text = [regex]::Replace($text, '(?m)^mod store;\s*$', "mod store;`r`n#[allow(dead_code)]`r`nmod state_manager;", 1)
    [System.IO.File]::WriteAllText($main, $text, [System.Text.UTF8Encoding]::new($false))
    Write-Host 'state_manager modulu main.rs dosyasina eklendi.' -ForegroundColor Green
}
Write-Host 'Canli API rotalari degistirilmedi; shadow-only varsayilan mod korunuyor.' -ForegroundColor Cyan
