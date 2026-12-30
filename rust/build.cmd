@echo off
rem Builds the native executable: rust\bin\WinSnowRoll.exe.
rem Needs only the Rust toolchain in its default location (%USERPROFILE%\.cargo). Nothing is
rem downloaded: the crate has no dependencies, so the build works offline.
setlocal
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if exist "%CARGO%" goto found
where cargo >nul 2>nul
if errorlevel 1 (
    echo cargo.exe was not found. Install Rust from https://rustup.rs, or put cargo on PATH.
    exit /b 1
)
set "CARGO=cargo"
:found
pushd "%~dp0" || exit /b 1
"%CARGO%" build --release --offline
if errorlevel 1 (
    popd
    exit /b 1
)
if not exist bin mkdir bin
copy /y target\release\WinSnowRoll.exe bin\WinSnowRoll.exe >nul
if errorlevel 1 (
    popd
    exit /b 1
)
echo Built bin\WinSnowRoll.exe
popd
