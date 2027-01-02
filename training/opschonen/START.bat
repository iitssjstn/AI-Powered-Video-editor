@echo off
chcp 65001 >nul
cd /d "%~dp0"
title Eigen AI trainen
set "UV_INSTALL_DIR=%~dp0hulp"
set "UV_NO_MODIFY_PATH=1"
set "UV_CACHE_DIR=%~dp0hulp\cache"
set "UV_PYTHON_INSTALL_DIR=%~dp0hulp\python"
set "HF_HOME=%~dp0model"
set "PYTHONUTF8=1"
set "PY=%~dp0hulp\omgeving\Scripts\python.exe"

if exist "hulp\klaar.txt" goto menu
echo Eenmalig klaarzetten. Er wordt ongeveer 15 GB gedownload, alles in deze map.
echo.
if not exist "hulp\uv.exe" powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://astral.sh/uv/install.ps1 | iex"
if not exist "hulp\uv.exe" goto mis
"hulp\uv.exe" venv --python 3.12 --clear "hulp\omgeving" || goto mis
"hulp\uv.exe" pip install --python "%PY%" --torch-backend=auto torch torchvision || goto mis
"hulp\uv.exe" pip install --python "%PY%" -r vereisten.txt || goto mis
echo klaar> "hulp\klaar.txt"

:menu
"%PY%" trainen.py controle || goto mis
echo.
echo   1  Proef (ongeveer 10 stappen, om te zien hoelang het duurt)
echo   2  Leren (gaat verder waar hij was; stoppen met Ctrl+C)
echo   3  Examen
echo   4  Sluiten
echo.
choice /c 1234 /n /m "Kies 1, 2, 3 of 4: "
if errorlevel 4 exit /b
if errorlevel 3 goto examen
if errorlevel 2 goto leren
"%PY%" trainen.py leren --proef
goto einde
:leren
"%PY%" trainen.py leren && "%PY%" trainen.py examen
goto einde
:examen
"%PY%" trainen.py examen
:einde
echo.
pause
goto menu
:mis
echo.
echo Er ging iets mis. Maak een foto van dit venster en stuur die naar Claude.
pause
