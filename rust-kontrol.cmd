@echo off
setlocal
cd /d "%~dp0"
where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust Cargo bulunamadi. Rustup kurulumunu ve PATH'i kontrol edin.
  pause
  exit /b 1
)
echo === MasaDeck Rust: cargo check ===
cargo check --workspace
if errorlevel 1 goto :fail
echo.
echo === MasaDeck Rust: cargo test ===
cargo test --workspace
if errorlevel 1 goto :fail
echo.
echo === MasaDeck Rust: release build ===
cargo build --workspace --release
if errorlevel 1 goto :fail
echo.
echo Rust ilk asama kontrolleri ve release derlemesi basarili.
pause
exit /b 0
:fail
echo.
echo Rust kontrolu basarisiz. Yukaridaki ilk hata ciktisini saklayin.
pause
exit /b 1
