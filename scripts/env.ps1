$root = Split-Path -Parent $PSScriptRoot
if (Test-Path "$root\.local\cargo\bin\rustup.exe") {
  $env:RUSTUP_HOME = "$root\.local\rustup"
  $env:CARGO_HOME = "$root\.local\cargo"
  $env:Path = "$env:CARGO_HOME\bin;$env:Path"
}
if (!$env:RUSTFLAGS) { $env:RUSTFLAGS = '-C target-feature=+crt-static' }
$env:CARGO_BUILD_JOBS = '8'
$env:CARGO_NET_RETRY = '5'
$env:CARGO_HTTP_TIMEOUT = '180'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_PROFILE_RELEASE_DEBUG = '0'

# The initial build uses Microsoft's x86-hosted x64 cross compiler with a local
# administrative SDK image. Leave standard Developer PowerShell setups intact.
function Initialize-BlackCoreLocalSdk {
  $vc = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\14.44.35207"
  $bin = "$vc\bin\Hostx86\x64"
  $kit = "$root\.local\sdk\Windows Kits\10"
  $sdkVersion = '10.0.26100.0'
  $libs = "$root\.local\tools\Microsoft.VC.14.44.17.14.CRT.x64.Store.base\Contents\VC\Tools\MSVC\14.44.35207\lib\x64"
  if ($env:VSCMD_ARG_TGT_ARCH -or !(Test-Path "$bin\cl.exe") -or
      !(Test-Path "$kit\Lib\$sdkVersion\um\x64\kernel32.lib") -or
      !(Test-Path "$libs\legacy_stdio_definitions.lib")) {return}
  $env:Path = "$bin;$kit\bin\$sdkVersion\x64;$env:Path"
  $env:LIB = "$vc\lib\x64;$libs;$kit\Lib\$sdkVersion\um\x64;$kit\Lib\$sdkVersion\ucrt\x64"
  $env:INCLUDE = "$vc\include;$kit\Include\$sdkVersion\ucrt;$kit\Include\$sdkVersion\shared;$kit\Include\$sdkVersion\um;$kit\Include\$sdkVersion\winrt"
  $env:WindowsSdkDir = "$kit\"
  $env:WindowsSDKVersion = "$sdkVersion\"
  $env:VCINSTALLDIR = (Split-Path (Split-Path (Split-Path $vc)))+'\'
  $env:VCToolsInstallDir = "$vc\"
  $env:CC_x86_64_pc_windows_msvc = "$bin\cl.exe"
  $env:CXX_x86_64_pc_windows_msvc = "$bin\cl.exe"
  $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "$bin\link.exe"
  $env:RC = "$kit\bin\$sdkVersion\x64\rc.exe"
  $env:AR_x86_64_pc_windows_msvc = "$bin\lib.exe"
  $env:VSCMD_ARG_TGT_ARCH = 'x64'
  $env:VSCMD_ARG_HOST_ARCH = 'x86'
  $env:VisualStudioVersion = '17.0'
  $env:Platform = 'x64'
}
Initialize-BlackCoreLocalSdk

