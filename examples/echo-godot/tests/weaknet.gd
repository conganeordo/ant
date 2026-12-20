extends Node

const Link = preload("res://addons/authoritative_link/client.gd")
var link := Link.new()
var cert := X509Certificate.new()
var port := 0
var profile := ""
var ready_link := false
var reason := ""
var unresolved: Array = []
var response_frames := {}

func _ready() -> void:
	for item in OS.get_cmdline_user_args():
		if item.begins_with("--port="): port=int(item.trim_prefix("--port="))
		if item.begins_with("--profile="): profile=item.trim_prefix("--profile=")
		if item.begins_with("--cert=") and cert.load(item.trim_prefix("--cert="))!=OK:
			_finish(false,"invalid certificate path")
			return
	add_child(link)
	link.ready_for_requests.connect(func():ready_link=true)
	link.response.connect(func(id,_op,bytes):response_frames[id]=[Time.get_ticks_msec(),bytes])
	link.disconnected.connect(func(why,ids):reason=why; unresolved=ids; ready_link=false)
	get_tree().create_timer(30.0).timeout.connect(func():_finish(false,"probe timeout"))
	call_deferred("_run")

func _wait(what: Callable, ms: int) -> bool:
	var end := Time.get_ticks_msec()+ms
	while not what.call() and Time.get_ticks_msec()<end:
		await get_tree().process_frame
	return what.call()

func _connect() -> bool:
	return link.connect_server("127.0.0.1",port,"localhost",cert)==OK and await _wait(func():return ready_link,7500)

func _run() -> void:
	if not await _connect():
		_finish(false,"no protocol handshake")
		return
	if profile=="silent":
		await get_tree().create_timer(2.0).timeout
		var submitted := Time.get_ticks_msec()
		var pending := link.request(40,PackedByteArray([21]))
		if pending==0 or not await _wait(func():return not reason.is_empty(),14000):
			_finish(false,"quiet socket was not rejected")
			return
		var elapsed := Time.get_ticks_msec()-submitted
		if reason!="request_timeout" or not unresolved.has(pending) or response_frames.has(pending) or elapsed<11400 or elapsed>13600:
			_finish(false,"wrong unknown-result or timeout policy")
			return
		if not await _connect():
			_finish(false,"fresh reconnect failed")
			return
		var fresh := link.request(40,PackedByteArray([44]))
		if not await _wait(func():return response_frames.has(fresh),1000) or response_frames.has(pending):
			_finish(false,"fresh response missing or stale request replayed")
			return
		_finish(true,"silent timeout_ms=%d unknown=true fresh=true replay=false"%elapsed)
		return
	var ms: Array[int] = []
	for i in range(15):
		var payload := PackedByteArray([i,30,255])
		var clicked := Time.get_ticks_msec()
		var id := link.request(40,payload)
		if id==0 or not await _wait(func():return response_frames.has(id),3000) or response_frames[id][1]!=payload:
			_finish(false,"echo failed at sample %d"%i)
			return
		ms.append(int(response_frames[id][0])-clicked)
	ms.sort()
	_finish(true,"%s n=%d p50_ms=%d p95_ms=%d max_ms=%d"%[profile,ms.size(),ms[7],ms[14],ms[14]])

func _finish(ok: bool, info: String) -> void:
	print("WEAKNET ", "PASS " if ok else "FAIL ",info)
	get_tree().quit(0 if ok else 1)
