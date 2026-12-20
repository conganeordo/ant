extends Node
## A bare Godot project's integration. All identities below are loopback fixtures.
const Link = preload("res://addons/authoritative_link/client.gd")
var link := Link.new()
var other := Link.new()
var returned := {}
var push_count := 0
var active_a := 0
var active_b := 0
var auth_b := 0
var rejected := false

func _ready() -> void:
	var port := 0
	var path := ""
	for arg in OS.get_cmdline_user_args():
		if arg.begins_with("--port="):
			port=int(arg.trim_prefix("--port="))
		if arg.begins_with("--cert="):
			path=arg.trim_prefix("--cert=")
	var certificate := X509Certificate.new()
	if certificate.load(path)!=OK:
		_finish(false, "local test certificate missing")
		return
	add_child(link)
	add_child(other)
	link.ready_for_requests.connect(_connected)
	link.response.connect(func(id, opcode, data): returned[id]=[opcode,data])
	link.request_error.connect(func(_id,opcode,code): rejected=opcode==99 and code=="not_authorized")
	link.pushed.connect(func(opcode,data):
		if opcode==42 and data==PackedByteArray([0,255,81]):
			push_count+=1
		if opcode==44 and data==PackedByteArray([9,0,201]):
			active_a+=1)
	other.response.connect(func(_id,opcode,_data):
		if opcode==43: auth_b+=1)
	other.pushed.connect(func(_opcode,_data): active_b+=1)
	get_tree().create_timer(12.0).timeout.connect(func(): _finish(false,"timeout"))
	if other.connect_server("127.0.0.1",port,"localhost",certificate)!=OK or link.connect_server("127.0.0.1",port,"localhost",certificate)!=OK:
		_finish(false,"connect start failed")

func _connected() -> void:
	var echo := link.request(40,PackedByteArray([7,0,255]))
	var with_push := link.request(41,PackedByteArray([0,255,81]))
	var abandoned := link.request(40,PackedByteArray([200]))
	var cancelled := link.cancel_wait(abandoned)
	link.request(99)
	var deadline := Time.get_ticks_msec()+8000
	while Time.get_ticks_msec()<deadline and (not returned.has(with_push) or push_count==0 or not rejected or other.phase!=Link.Phase.READY):
		await get_tree().process_frame
	var first_ok: bool=cancelled and returned.has(echo) and returned[echo][1]==PackedByteArray([7,0,255]) and returned.has(with_push) and not returned.has(abandoned) and push_count==1 and rejected
	if not first_ok or other.phase!=Link.Phase.READY:
		_finish(false,"echo, push, denial or local cancellation")
		return
	var auth_a := link.request(43,"local-fixture-token-a".to_utf8_buffer())
	var b_req := other.request(43,"local-fixture-token-b".to_utf8_buffer())
	if auth_a == 0 or b_req == 0:
		_finish(false,"test authentication not sent")
		return
	while Time.get_ticks_msec()<deadline and (not returned.has(auth_a) or auth_b==0):
		await get_tree().process_frame
	var idle_first := active_a==0 and active_b==0 and returned.has(auth_a) and auth_b==1
	# No requests from either client past this point. The host worker sends after auth replies.
	await get_tree().create_timer(1.4).timeout
	_finish(idle_first and active_a==1 and active_b==0 and other.phase==Link.Phase.READY,
		"echo, local cancel, authenticated idle push A=1 B=0")

func _finish(ok: bool, summary: String) -> void:
	if ok:
		print("STANDALONE_SMOKE OK: ",summary)
	else:
		printerr("STANDALONE_SMOKE FAILED: ",summary)
	get_tree().quit(0 if ok else 1)
