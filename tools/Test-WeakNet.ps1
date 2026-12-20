param([string]$Godot=$env:GODOT_BIN)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
if(-not $Godot -and (Test-Path -LiteralPath (Join-Path $root '.godot-path'))){$Godot=(Get-Content -LiteralPath (Join-Path $root '.godot-path') -Raw).Trim()}
if(-not $Godot){$app=Get-Command godot -ErrorAction SilentlyContinue;if($app){$Godot=$app.Source}}
if(-not $Godot -or -not (Test-Path -LiteralPath $Godot -PathType Leaf)){throw 'Set GODOT_BIN or use -Godot.'}
& cargo build --locked --manifest-path (Join-Path $root 'rust/Cargo.toml') --features local-tls --examples
if($LASTEXITCODE -ne 0){throw 'Fixture build failed.'}
$bin=Join-Path $root 'rust/target/debug/examples'
$scratch=Join-Path $root ('.test-run/weaknet-'+[Guid]::NewGuid().ToString('N'))
$cert=Join-Path $scratch 'identity'
$project=Join-Path $scratch "godot"
$addons=Join-Path $project "addons"
$null=New-Item -ItemType Directory -Path $addons -Force
foreach($file in @("project.godot", "echo.tscn", "echo.gd", "tests")){
  Copy-Item -LiteralPath (Join-Path $root ("examples/echo-godot/"+$file)) -Destination $project -Recurse
}
Copy-Item -LiteralPath (Join-Path $root "addons/authoritative_link") -Destination $addons -Recurse
& (Join-Path $bin 'echo.exe') cert $cert
if($LASTEXITCODE -ne 0){throw 'Fixture cert failed.'}
function Start-Fixture($name,$arguments){
  $out=Join-Path $scratch "$name.stdout.log"
  $p=Start-Process -FilePath (Join-Path $bin "$name.exe") -ArgumentList $arguments -RedirectStandardOutput $out -RedirectStandardError (Join-Path $scratch "$name.stderr.log") -WindowStyle Hidden -PassThru
  try {
    for($step=0;$step -lt 100;$step++){
      $p.Refresh()
      if($p.HasExited){throw "$name stopped; see fixture logs"}
      if(Test-Path -LiteralPath $out){
        $raw=Get-Content -LiteralPath $out -Raw -ErrorAction SilentlyContinue
        if($raw -match 'READY (\d+)'){return @($p,[int]$Matches[1])}
      }
      Start-Sleep -Milliseconds 50
    }
    throw "Fixture startup timeout: $name"
  }catch{Stop-Owned $p;throw}
}
function Stop-Owned($p){$p.Refresh();if(-not $p.HasExited){Stop-Process -InputObject $p -ErrorAction SilentlyContinue}}
function Probe($profile,$port){
  & $Godot --headless --path $project res://tests/weaknet.tscn -- "--port=$port" "--profile=$profile" "--cert=$(Join-Path $cert 'localhost.pem')"
  if($LASTEXITCODE -ne 0){throw "Probe failed: $profile"}
}
$server,$port=Start-Fixture 'echo' ('serve "'+$cert+'"')
try{
  Probe 'direct' $port
  foreach($plan in @(@('rtt100',50,0,0),@('rtt100jitter',50,18,0),@('silent',0,0,1500))){
    $relay,$via=Start-Fixture 'weaknet_relay' "$port $($plan[1]) $($plan[2]) $($plan[3])"
    try{Probe $plan[0] $via}finally{Stop-Owned $relay}
  }
}finally{Stop-Owned $server}
