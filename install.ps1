[CmdletBinding(DefaultParameterSetName='Channel')]
param(
    [Parameter(ParameterSetName='Channel')][ValidateSet('stable','rc')][string]$Channel='stable',
    [Parameter(ParameterSetName='Version',Mandatory=$true)][string]$Version
)
$ErrorActionPreference = 'Stop'
$Key = 'MIIBigKCAYEA4rgO1UnidmM+L0qw3KHunvy4vVP/k3mrkmcYKU8vJ1pNBo/5mYxcTW+AyAkwv69kkv9lOgVI7S2/dQN2ST6OLhK/lPxR/JlwpdfucEaYLtU/9k/elANnxlb1tZK+vwTR9uC6DeDhuk3bgiwRfQ93OXqEHbgNm0bn2rPEvEFEbsbtTG9h0wP8hIVFk91mU8Kpw7p4Y8g8roBMwzYZOfAEGB4RtbKnqgV1jISWQ/5HQZDLMNLjKuBOjrzFpHEzKCNmHMhrHu1nvxiFLzpXbgHhkH4ebOgP5Rin3XOyXBsOAifSTxN6tNd9uyyPISiykmfMkZChqXpfKl6Gq2++Ivwp7HKM0enRMVKWxzwkAYwzEjU1iJMbxBBYoAkpcutH7SIx8NlIPGTtkPqEfv808wQO2f43BrYlEPXR81rg7/W/bSURqBoI5ygKsHtLX7Eq8j+3pFBwdV2+zwLuTMZKQcMKtIa+wN7knSa96CNS5FwkVNmf7WN/1PRThiIAuwwtE8SjAgMBAAE='
$Repo = 'AryanK1511/tokonomi'
$LabelPattern = '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-rc\.([1-9][0-9]*))?\z'
if ($Version -and $Version -cnotmatch $LabelPattern) { throw 'Invalid version' }
$Arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($Arch -ne 'AMD64') { throw 'Requires Windows x64' }
$Dir = Join-Path $env:LOCALAPPDATA 'Tokonomi\bin'
$Exe = Join-Path $Dir 'tokonomi.exe'
$Marker = Join-Path $Dir '.tokonomi-installed'
$Other = Get-Command tokonomi.exe -CommandType Application -ErrorAction SilentlyContinue
if ($Other -and $Other.Source -ne $Exe) { throw "Found $($Other.Source). Upgrade it or uninstall before switching." }
if ((Test-Path $Exe) -and (Test-Path $Marker)) {
    $Target = if ($Version) { $Version } else { $Channel.ToLowerInvariant() }
    & $Exe upgrade $Target
    if ($LASTEXITCODE -ne 0) { throw 'Upgrade failed' }
    return
}
foreach ($Item in @($Exe, $Marker, (Join-Path $Dir 'release.json'))) {
    if (Test-Path $Item) { throw "Found $Item. Remove the conflicting installation first." }
}
if ($Key -eq 'UNCONFIGURED') { throw 'No pinned release key in installer' }
if (!$Version) {
    $Page = 1
    $Candidates = do {
        $Rows = @(Invoke-RestMethod "https://api.github.com/repos/$Repo/releases?per_page=100&page=$Page")
        $Rows = @($Rows | ForEach-Object { $_ })
        foreach ($Row in $Rows) {
            if (!$Row.draft -and $Row.tag_name.StartsWith('v') -and $Row.tag_name.Substring(1) -cmatch $LabelPattern) {
                $RC = [long]$Matches[4]
                if ($Row.prerelease -eq ($RC -gt 0) -and ($Channel -eq 'rc' -or !$RC)) {
                    [pscustomobject]@{ Name=$Row.tag_name.Substring(1); Major=[long]$Matches[1]; Minor=[long]$Matches[2]; Patch=[long]$Matches[3]; Stable=(!$RC); RC=$RC }
                }
            }
        }
        $Page++
    } while ($Rows.Count -eq 100)
    $Latest = $Candidates | Sort-Object Major,Minor,Patch,Stable,RC -Descending | Select-Object -First 1
    if ($Channel -eq 'rc' -and (!$Latest -or $Latest.Stable)) { throw 'No active rc' }
    if (!$Latest) { throw 'No stable release. Use -Channel rc to opt into testing.' }
    $Version = $Latest.Name
}
$Base = "https://github.com/$Repo/releases/download/v$Version"
$Temp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$Created = @()
$OldPath = [Environment]::GetEnvironmentVariable('Path','User')
$AddPath = ($env:Path -split ';') -notcontains $Dir -and ($OldPath -split ';') -notcontains $Dir
New-Item -ItemType Directory -Path $Temp | Out-Null
try {
    $Sums = Join-Path $Temp 'SHA256SUMS'
    $Sig = "$Sums.sig"
    Invoke-WebRequest "$Base/SHA256SUMS" -OutFile $Sums -UseBasicParsing
    Invoke-WebRequest "$Base/SHA256SUMS.sig" -OutFile $Sig -UseBasicParsing
    $RSA = [Security.Cryptography.RSA]::Create()
    # A pinned PKCS#1 RSA-3072 public key with exponent 65537.
    $Der = [Convert]::FromBase64String($Key)
    if ($Der.Length -ne 398) { throw 'Invalid pinned key' }
    $Parameters = New-Object Security.Cryptography.RSAParameters
    $Parameters.Modulus = [byte[]]$Der[9..392]
    $Parameters.Exponent = [byte[]](1,0,1)
    $RSA.ImportParameters($Parameters)
    if (!$RSA.VerifyData([IO.File]::ReadAllBytes($Sums),[IO.File]::ReadAllBytes($Sig),[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pkcs1)) { throw 'Bad release signature' }
    $Lines = Get-Content $Sums
    if ($Lines[0] -cne "# tokonomi $Version") { throw 'Wrong release label' }
    $Checks = @{}
    foreach ($Line in $Lines[1..($Lines.Length-1)]) {
        if ($Line -cnotmatch '^([0-9a-f]{64})  (.+)$' -or $Checks.ContainsKey($Matches[2])) { throw 'Invalid checksum list' }
        $Checks[$Matches[2]] = $Matches[1]
    }
    function Confirm-Checksum($Path, $Name) {
        if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Checks[$Name]) { throw "Invalid checksum for $Name" }
    }
    $Name = 'tokonomi-windows-x64'
    $Archive = Join-Path $Temp "$Name.zip"
    Invoke-WebRequest "$Base/$Name.zip" -OutFile $Archive -UseBasicParsing
    Confirm-Checksum $Archive "$Name.zip"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $Zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        if ($Zip.Entries.Count -ne 2) { throw 'Unexpected ZIP contents' }
        foreach ($File in @('tokonomi.exe','release.json')) {
            $Entry = $Zip.GetEntry($File)
            if (!$Entry -or (($Entry.ExternalAttributes -shr 16) -band 0xf000) -eq 0xa000) { throw 'Invalid ZIP member' }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($Entry,(Join-Path $Temp $File))
        }
    } finally { $Zip.Dispose() }
    Confirm-Checksum (Join-Path $Temp 'tokonomi.exe') "$Name.bin"
    Confirm-Checksum (Join-Path $Temp 'release.json') "$Name.release.json"
    $Info = Get-Content (Join-Path $Temp 'release.json') -Raw | ConvertFrom-Json
    if ($Info.platform -cne 'windows-x64' -or $Info.label -cne $Version -or $Info.sha256 -ne $Checks["$Name.bin"]) { throw 'Invalid release metadata' }
    $Mark = if ($AddPath) { 'windows-path' } else { '' }
    [IO.File]::WriteAllText((Join-Path $Temp '.tokonomi-installed'),$Mark)
    [IO.Directory]::CreateDirectory($Dir) | Out-Null
    foreach ($File in @('release.json','.tokonomi-installed','tokonomi.exe')) {
        $Path = Join-Path $Dir $File
        [IO.File]::Copy((Join-Path $Temp $File),$Path,$false)
        $Created += $Path
    }
    if ($AddPath) { [Environment]::SetEnvironmentVariable('Path',"$OldPath;$Dir",'User') }
} catch {
    foreach ($Path in $Created) { Remove-Item -LiteralPath $Path }
    throw
} finally { Remove-Item -LiteralPath $Temp -Recurse }
if ($AddPath) { $env:Path += ";$Dir" }
Write-Output "Installed tokonomi $Version at $Exe. Run tokonomi --version in this terminal."
