param([string]$Godot=$env:GODOT_BIN)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
$root=Split-Path -Parent $PSScriptRoot
if(-not $Godot -and (Test-Path -LiteralPath (Join-Path $root '.godot-path'))){
  $Godot=(Get-Content -LiteralPath (Join-Path $root '.godot-path') -Raw).Trim()
}
if(-not $Godot){$app=Get-Command godot -ErrorAction SilentlyContinue;if($app){$Godot=$app.Source}}
if(-not $Godot -or -not (Test-Path -LiteralPath $Godot -PathType Leaf)){throw 'Set GODOT_BIN or use -Godot.'}
$manifest=Join-Path $root 'rust/Cargo.toml'
& cargo build --locked --manifest-path $manifest --example echo --features local-tls
if($LASTEXITCODE -ne 0){throw 'Build failed.'}
$exe=Join-Path $root 'rust/target/debug/examples/echo.exe'
$isolated=Join-Path $root ('.test-run/independent install '+[Guid]::NewGuid().ToString('N'))
$project=Join-Path $isolated 'godot'
$addons=Join-Path $project 'addons'
$null=New-Item -ItemType Directory -Path $addons -Force
foreach($file in @('project.godot','echo.tscn','echo.gd')){
  Copy-Item -LiteralPath (Join-Path $root ('examples/echo-godot/'+ $file)) -Destination $project
}
Copy-Item -LiteralPath (Join-Path $root 'addons/authoritative_link') -Destination $addons -Recurse
$certs=Join-Path $isolated 'certs'
& $exe cert $certs
if($LASTEXITCODE -ne 0){throw 'Create test identity failed.'}
$out=Join-Path $isolated 'stdout.log'; $err=Join-Path $isolated 'stderr.log'
$process=Start-Process -FilePath $exe -ArgumentList ('serve "'+$certs+'"') -RedirectStandardOutput $out -RedirectStandardError $err -WindowStyle Hidden -PassThru
try{
  $port=0
  for($i=0;$i -lt 100 -and $port -eq 0;$i++){
    $process.Refresh()
    if($process.HasExited){throw "Echo server stopped; see $err"}
    if(Test-Path -LiteralPath $out){
      $msg=Get-Content -LiteralPath $out -Raw -ErrorAction SilentlyContinue
      if($msg -match 'READY (\d+)'){$port=[int]$Matches[1]}
    }
    if($port -eq 0){Start-Sleep -Milliseconds 50}
  }
  if($port -eq 0){throw 'Echo startup timeout.'}
  if(Test-Path -LiteralPath (Join-Path $project '.godot')){throw 'Smoke was not isolated.'}
  & $Godot --headless --path $project -- "--port=$port" "--cert=$(Join-Path $certs 'localhost.pem')"
  if($LASTEXITCODE -ne 0){throw "Standalone smoke failed; see $isolated"}
  $hostLog=Get-Content -LiteralPath $out -Raw
  if($hostLog -notmatch "ACTIVE_PUSH_WRITTEN" -or $hostLog -notmatch "ACTIVE_PUSH_DENIED"){throw "Server did not confirm target and denial; see $isolated"}
  Write-Output "STANDALONE_SERVER OK: authorized write and forbidden target rejected"
}finally{
  $process.Refresh()
  if(-not $process.HasExited){Stop-Process -InputObject $process -ErrorAction SilentlyContinue}
}
