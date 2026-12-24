@echo off
chcp 65001 >nul
rem Пересборка из исходников. Нужен Rust: https://rustup.rs
cargo test --release || goto :fail
cargo build --release || goto :fail
copy /y target\release\WraeScope.exe WraeScope.exe
echo Готово: WraeScope.exe
pause
exit /b 0
:fail
echo Сборка не удалась, текст ошибки выше.
pause
