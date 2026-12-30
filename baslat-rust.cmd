@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
title MasaDeck Rust Gateway

where node >nul 2>nul
if errorlevel 1 (
  echo Node.js bulunamadi. Mevcut islev motoru henuz Node.js gerektiriyor.
  echo https://nodejs.org adresinden Node.js 22 veya ustunu kurun.
  pause
  exit /b 1
)
where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust Cargo bulunamadi. rustup kurulumunu ve PATH'i kontrol edin.
  pause
  exit /b 1
)

netstat -ano | findstr /R /C:":8787 .*LISTENING" >nul
if errorlevel 1 (
  echo Eski MasaDeck islev motoru 8787 portunda baslatiliyor...
  powershell -NoProfile -Command "Start-Process -FilePath 'node.exe' -ArgumentList @('server\index.js', '--ac') -WorkingDirectory '%CD%' -WindowStyle Minimized"
  for /L %%i in (1,1,10) do (
    powershell -NoProfile -Command "try { $r = Invoke-RestMethod 'http://127.0.0.1:8787/api/state' -TimeoutSec 2; if ($r.cfg -and $null -ne $r.rev) { exit 0 } else { exit 1 } } catch { exit 1 }" >nul 2>nul
    if not errorlevel 1 goto :backend_ready
    timeout /t 1 /nobreak >nul
  )
  echo Node uyumluluk servisi baslatilamadi. server\index.js ve 8787 portunu kontrol edin.
  pause
  exit /b 1
) else (
  powershell -NoProfile -Command "try { $r = Invoke-RestMethod 'http://127.0.0.1:8787/api/state' -TimeoutSec 2; if ($r.cfg -and $null -ne $r.rev) { exit 0 } else { exit 1 } } catch { exit 1 }" >nul 2>nul
  if errorlevel 1 (
    echo 8787 portunda MasaDeck disinda bir servis olabilir. Guvenlik icin baslatma durduruldu.
    pause
    exit /b 1
  )
)

:backend_ready
echo.
echo Rust arayuzu: http://127.0.0.1:8789
echo Node uyumluluk motoru: http://127.0.0.1:8787
echo Telefon HTTPS eslestirmesi simdilik Node tarafinda 8788 portunda kalir.
echo Durdurmak icin bu pencereyi kapatin. Node uyumluluk penceresi ayri calisir.
echo.
cargo run --release --manifest-path rust\Cargo.toml
if errorlevel 1 (
  echo Rust Gateway baslatilamadi. Yukaridaki hatayi saklayin.
  pause
)
