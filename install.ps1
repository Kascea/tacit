# Installs Tacit on Windows from its GitHub releases:
#
#   irm https://raw.githubusercontent.com/Kascea/tacit/main/install.ps1 | iex
#
# Without a version it installs the latest release. Set TACIT_VERSION to
# install a particular one, such as v0.4.0, and TACIT_INSTALL_DIR to install
# somewhere other than %LOCALAPPDATA%\Programs\tacit. It needs no
# administrator rights, and adds the folder to your user PATH.

# A function, so that a download that is cut off runs nothing. It throws
# rather than exits, so that a failure does not close the shell running it.
function Install-Tacit {
    param([string]$Version = $env:TACIT_VERSION)

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # the progress bar slows downloads down
    # Windows PowerShell 5.1 does not offer TLS 1.2 by default, and GitHub needs it.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    if (-not $Version) { $Version = 'latest' }
    $dir = if ($env:TACIT_INSTALL_DIR) { $env:TACIT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\tacit' }

    # Windows on Arm runs the x64 build.
    $archive = 'tacit-windows-x64.zip'
    $releases = 'https://github.com/Kascea/tacit/releases'
    $url = if ($Version -eq 'latest') { "$releases/latest/download" } else { "$releases/download/v$($Version.TrimStart('v'))" }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        foreach ($file in $archive, 'checksums.txt') {
            try {
                Invoke-WebRequest -UseBasicParsing -Uri "$url/$file" -OutFile (Join-Path $tmp $file)
            } catch {
                throw "tacit install: could not download $url/$file"
            }
        }

        $line = Get-Content (Join-Path $tmp 'checksums.txt') | Where-Object { ($_ -split '\s+')[1] -eq $archive }
        if (-not $line) { throw "tacit install: checksums.txt does not list $archive" }
        $expected = ($line -split '\s+')[0]
        $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $archive)).Hash
        if ($actual -ne $expected) { throw "tacit install: the checksum of $archive does not match" }

        Expand-Archive -Path (Join-Path $tmp $archive) -DestinationPath $tmp -Force
        & (Join-Path $tmp 'tacit.exe') --help | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'tacit install: the binary does not run on this system' }

        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        Copy-Item (Join-Path $tmp 'tacit.exe') (Join-Path $dir 'tacit.exe') -Force
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    Write-Host "Installed tacit ($Version) to $dir\tacit.exe"
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not (($userPath -split ';') -contains $dir)) {
        $joined = if ($userPath) { "$userPath;$dir" } else { $dir }
        [Environment]::SetEnvironmentVariable('Path', $joined, 'User')
        Write-Host "Added $dir to your PATH. Terminals that were already open need restarting to find it."
    }
    if (-not (($env:Path -split ';') -contains $dir)) { $env:Path = "$env:Path;$dir" }
}

Install-Tacit @args
