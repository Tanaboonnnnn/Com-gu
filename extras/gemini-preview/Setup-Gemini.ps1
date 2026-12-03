[CmdletBinding()]
param(
 [Parameter(Mandatory=$true)][string]$WorkspaceDirectory,
 [Parameter(Mandatory=$true)][ValidatePattern('^[A-Za-z0-9][A-Za-z0-9_-]{0,79}$')][string]$WorkspaceAlias,
 [Parameter(Mandatory=$true)][ValidatePattern('^https://[a-z0-9][a-z0-9.-]+\.ts\.net$')][string]$Issuer,
 [ValidateRange(1024,65535)][int]$Port=18787,
 [switch]$StartAtLogon
)
$ErrorActionPreference='Stop'
$node=(Get-Command node.exe -ErrorAction Stop).Source
$major=[int]((& $node --version).TrimStart('v').Split('.')[0])
if ($major -lt 22) { throw 'Node.js 22 or newer is required for the optional Gemini preview.' }
if (!(Test-Path -LiteralPath $WorkspaceDirectory -PathType Container)) { throw 'Provide an existing folder already approved in ComGu.' }
$fixture=Join-Path (Get-Item -LiteralPath $WorkspaceDirectory).FullName '.comgu-gemini-fixture.txt'
$expected='COMGU_GEMINI_SYNTHETIC_CHECK_715b'
if (!(Test-Path -LiteralPath $fixture)) { [IO.File]::WriteAllText($fixture,$expected) }
if ((Get-Item -LiteralPath $fixture).Length -ne $expected.Length -or [IO.File]::ReadAllText($fixture) -cne $expected) { throw 'The fixture already exists with unexpected content; no overwrite was performed.' }
$runtime=Join-Path $env:LOCALAPPDATA 'ComGuGeminiPreview\runtime'
if (Test-Path -LiteralPath $runtime) { throw 'Preview is already staged; this setup never overwrites a service or its OAuth state.' }
if (Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue) { throw 'The preview port is occupied; no existing process was stopped.' }
$virtual="/$WorkspaceAlias/.comgu-gemini-fixture.txt"
& $node (Join-Path $PSScriptRoot 'run-gateway.mjs') --issuer $Issuer --fixture $virtual --smoke
if ($LASTEXITCODE) { throw 'The local ComGu read and authentication preflight did not pass.' }
$startup=Join-Path ([Environment]::GetFolderPath('Startup')) 'ComGu Gemini Preview.lnk'
$pair=Join-Path ([Environment]::GetFolderPath('Programs')) 'Pair ComGu Gemini Preview.lnk'
if ((Test-Path -LiteralPath $startup) -or (Test-Path -LiteralPath $pair)) {throw 'A preview shortcut already exists; nothing was overwritten.'}
New-Item -ItemType Directory -Path $runtime -Force | Out-Null
foreach($name in @('boundary.mjs','gateway.mjs','pairing.mjs','run-gateway.mjs','pair-local.mjs')){
 Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $runtime
}
$gateway=Join-Path $runtime 'run-gateway.mjs'
$argLine='"'+$gateway+'" --issuer '+$Issuer+' --port '+$Port+' --fixture '+$virtual
$proc=Start-Process -FilePath $node -ArgumentList $argLine -WorkingDirectory $runtime -WindowStyle Hidden -PassThru
try {
 $listen=$false
 for($i=0;$i -lt 30 -and !$listen;$i++){Start-Sleep -Milliseconds 200;$listen=[bool](Get-NetTCPConnection -State Listen -LocalAddress 127.0.0.1 -LocalPort $Port -OwningProcess $proc.Id -ErrorAction SilentlyContinue)}
 if (!$listen) {throw 'Gateway did not bind to loopback.'}
 $url="http://127.0.0.1:$Port"
 $m=Invoke-RestMethod -TimeoutSec 5 -Uri "$url/.well-known/oauth-protected-resource/mcp"
 if($m.resource -cne "$Issuer/mcp"){throw 'Wrong resource metadata.'}
 foreach($header in @('Accept: application/json','Authorization: Bearer xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx')){
   $code=& curl.exe -sS --max-time 5 -o NUL -w '%{http_code}' -X POST -H $header "$url/mcp"
   if($LASTEXITCODE -or $code -ne '401'){throw 'The no-credential/invalid-credential gate did not pass.'}
 }
 [pscustomobject]@{Pid=$proc.Id;Issuer=$Issuer;Port=$Port;Fixture=$virtual} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $runtime 'deployment.json') -Encoding utf8
 $pairCmd=Join-Path $runtime 'Pair.cmd'
 $pairCommand='"'+$node+'" "'+(Join-Path $runtime 'pair-local.mjs')+'" '+$Issuer+' '+$Port
 @('@echo off',$pairCommand,'pause') | Set-Content -LiteralPath $pairCmd -Encoding ascii
 $w=New-Object -ComObject WScript.Shell
 $s=$w.CreateShortcut($pair);$s.TargetPath=$pairCmd;$s.WorkingDirectory=$runtime;$s.Save()
 if($StartAtLogon){$s=$w.CreateShortcut($startup);$s.TargetPath=$node;$s.Arguments=$argLine;$s.WorkingDirectory=$runtime;$s.WindowStyle=7;$s.Save()}
 Write-Output "Preview running only on 127.0.0.1:$Port. No Funnel was created."
} catch {
 Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
 throw
}
