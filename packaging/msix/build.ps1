# Packs target/release/rust-dj-deck.exe for the Microsoft Store, which signs it. Output: target/msix/rust-dj-deck.msix
$ErrorActionPreference = 'Stop'
$root = Resolve-Path "$PSScriptRoot/../.."
$kit = Get-ChildItem "${env:ProgramFiles(x86)}/Windows Kits/10/bin/10.*/x64/makeappx.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1 -ExpandProperty DirectoryName
if (-not $kit) { throw 'Windows SDK not found' }
$version = [regex]::Match((Get-Content "$root/Cargo.toml" -Raw), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
if (-not $version) { throw 'No version in Cargo.toml' }

$out = "$root/target/msix"
$layout = "$out/layout"
Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
New-Item $layout -ItemType Directory -Force | Out-Null
Copy-Item "$PSScriptRoot/Assets", "$root/target/release/rust-dj-deck.exe", "$root/LICENSE" $layout -Recurse
# The Store keeps the fourth number for itself.
(Get-Content "$PSScriptRoot/AppxManifest.xml" -Raw).Replace('Version="0.0.0.0"', "Version=`"$version.0`"") |
    Set-Content "$layout/AppxManifest.xml" -NoNewline

function Invoke-Kit($tool, $arguments) {
    $log = & "$kit/$tool.exe" @arguments 2>&1
    if ($LASTEXITCODE) { $log | Out-Host; throw "$tool failed" }
}
Invoke-Kit makepri @('createconfig', '/cf', "$out/priconfig.xml", '/dq', 'en-US', '/pv', '10.0.0', '/o')
# One resources.pri: the default config splits it by language and scale for bundles.
(Get-Content "$out/priconfig.xml" -Raw) -replace '(?s)<packaging>.*?</packaging>', '' | Set-Content "$out/priconfig.xml"
Invoke-Kit makepri @('new', '/pr', $layout, '/cf', "$out/priconfig.xml", '/of', "$layout/resources.pri", '/mn', "$layout/AppxManifest.xml", '/o')
Invoke-Kit makeappx @('pack', '/d', $layout, '/p', "$out/rust-dj-deck.msix", '/o')
"$out/rust-dj-deck.msix ($version.0)"
