@echo off
setlocal
title Canary - OTClient 15.25
pushd "%~dp0" || exit /b 1
if exist ".venv\Scripts\python.exe" (
  ".venv\Scripts\python.exe" servidor.py --abrir
) else (
  python servidor.py --abrir
)
if errorlevel 1 pause
popd
