# Installs the latest Quarry on Windows, for the current user.
#
#   irm https://raw.githubusercontent.com/Dipendra-creator/quarry/main/install.ps1 | iex
#
# It downloads the installer for this computer from Quarry's GitHub releases, checks it
# against the release's SHA256SUMS.txt, and runs it without administrator rights.
# $env:QUARRY_VERSION = '0.8.0' picks a version.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $repo = 'https://github.com/Dipendra-creator/quarry'

    # The registry names the real processor, also for a shell that runs emulated.
    $cpu = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
    $arch = switch ($cpu) {
        'ARM64' { 'arm64' }
        'AMD64' { 'x64' }
        default { throw "Quarry was not installed: there is no package for a $cpu processor." }
    }

    $version = "$env:QUARRY_VERSION".TrimStart('v')
    if (-not $version) {
        # The page of the latest release leads to its tag. This needs no API and has no limit.
        $request = [Net.WebRequest]::Create("$repo/releases/latest")
        $request.Method = 'HEAD'
        $response = $request.GetResponse()
        $version = ($response.ResponseUri.AbsolutePath -split '/v')[-1]
        $response.Close()
    }
    if ($version -notmatch '^\d+\.\d+\.\d+') { throw "Quarry was not installed: '$version' is not a version." }

    $file = "QuarrySetup-$version-$arch.exe"
    $work = Join-Path ([IO.Path]::GetTempPath()) ("quarry-" + [guid]::NewGuid())
    New-Item -ItemType Directory $work | Out-Null
    try {
        $setup = Join-Path $work $file
        $sums = Join-Path $work 'SHA256SUMS.txt'
        Write-Host "Downloading Quarry $version for Windows $arch"
        Invoke-WebRequest -UseBasicParsing "$repo/releases/download/v$version/$file" -OutFile $setup
        Invoke-WebRequest -UseBasicParsing "$repo/releases/download/v$version/SHA256SUMS.txt" -OutFile $sums

        $line = Get-Content $sums | Where-Object { ($_ -split '\s+')[1] -eq $file }
        if (-not $line) { throw "Quarry was not installed: the release has no checksum for $file." }
        $wanted = ($line -split '\s+')[0]
        if ((Get-FileHash $setup -Algorithm SHA256).Hash -ne $wanted) {
            throw "Quarry was not installed: $file does not match its checksum."
        }

        $run = Start-Process $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER' -Wait -PassThru
        if ($run.ExitCode -ne 0) { throw "Quarry was not installed: the installer ended with code $($run.ExitCode)." }
        Write-Host "Quarry $version is installed. Open it from the Start menu."
    }
    finally {
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}
