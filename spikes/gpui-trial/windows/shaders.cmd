@echo off
rem Compiles GPUI 0.3.0's shaders on a Windows machine that has the Windows SDK (fxc.exe); it installs and changes nothing else.
rem Run it in this folder: it looks for fxc.exe in the PATH and in the Windows SDK. Or give the path of fxc.exe as the first argument.
rem Copy the 16 .cso files it makes back beside this file; win-release.sh builds the program with them.
setlocal
set FXC=%~1
if not "%FXC%"=="" goto found
for %%f in (fxc.exe) do if not "%%~$PATH:f"=="" set "FXC=%%~$PATH:f"
if not "%FXC%"=="" goto found
for /d %%v in ("%ProgramFiles(x86)%\Windows Kits\10\bin\10.*") do if exist "%%~v\x64\fxc.exe" set "FXC=%%~v\x64\fxc.exe"
if not "%FXC%"=="" goto found
echo fxc.exe not found: the Windows SDK is not installed in its usual folder. Give the path of fxc.exe as the first argument.
exit /b 1
:found
echo using "%FXC%"
for %%m in (quad opaque_quad shadow path_tile underline monochrome_sprite subpixel_sprite polychrome_sprite) do (
  "%FXC%" /nologo /T vs_4_1 /E %%m_vertex /Fo %%m_vs.cso /O3 shaders.hlsl || exit /b 1
  "%FXC%" /nologo /T ps_4_1 /E %%m_fragment /Fo %%m_ps.cso /O3 shaders.hlsl || exit /b 1
)
echo 16 files compiled
