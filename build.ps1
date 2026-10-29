$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
New-Item -ItemType Directory -Force dist | Out-Null
$compiler = Get-Command gcc -ErrorAction SilentlyContinue
if ($compiler) { $gcc = $compiler.Source }
elseif (Test-Path 'C:\msys64\ucrt64\bin\gcc.exe') { $gcc = 'C:\msys64\ucrt64\bin\gcc.exe' }
else { throw '64비트 MinGW-w64 GCC를 설치하고 PATH에 추가하세요.' }
if (!(Test-Path 'vendor\include\fpdfview.h')) { throw '먼저 .\setup.ps1을 실행하세요.' }
$env:PATH = (Split-Path $gcc) + ';' + $env:PATH
& $gcc main.c vendor/bin/pdfium.dll -o dist/DaPDF.exe -std=c11 -O2 -Wall -Wextra -Werror -municode -mwindows -static-libgcc -lcomdlg32 -lshell32 -lgdi32 -luser32
if ($LASTEXITCODE -ne 0) { throw '컴파일 실패' }
Copy-Item vendor/bin/pdfium.dll dist/pdfium.dll -Force
Copy-Item vendor/LICENSE* dist -Force
Copy-Item vendor/licenses dist/licenses -Recurse -Force
Write-Host '완료: dist\DaPDF.exe'
