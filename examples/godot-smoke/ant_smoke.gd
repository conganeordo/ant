extends SceneTree
## Blank-project smoke. This script is not part of the addon.
const Link = preload("res://addons/authoritative_link/client.gd")

var endpoint := 7443
var cert: X509Certificate

func _initialize() -> void:
	_run.call_deferred()

func _run() -> void:
	var cert_path := ""
	var wrong_cert_path := ""
	for arg: String in OS.get_cmdline_user_args():
		if arg.begins_with("--port="):
			endpoint = int(arg.trim_prefix("--port="))
		elif arg.begins_with("--cert="):
			cert_path = arg.trim_prefix("--cert=")
		elif arg.begins_with("--wrong-cert="):
			wrong_cert_path = arg.trim_prefix("--wrong-cert=")
	cert = X509Certificate.new()
	if not _check(not cert_path.is_empty() and cert.load(cert_path) == OK,
			"provide --cert=<absolute path to the generated localhost.pem>"):
		return
	var a := _new_link()
	var b := _new_link()
	if not _check(_connect(a, "localhost", cert) and _connect(b, "localhost", cert), "start TLS"):
		return
	if not await _until(func(): return int(a.ready) == 1 and int(b.ready) == 1, "both trusted TLS"):
		return
	print("PASS validated TLS (localhost) A+B")

	var a_login := _request(a, 40, "demo-a")
	var b_login := _request(b, 40, "demo-b")
	if not await _until(func(): return a.answers.has(a_login) and b.answers.has(b_login), "demo login A+B"):
		return
	var echo := _request(a, 41, "hello, ant")
	if not await _until(func(): return a.answers.has(echo), "echo"):
		return
	if not _check(a.answers[echo] == "hello, ant", "request and exact response"):
		return
	print("PASS request ID and transparent payload")
	if not await _until(func(): return not a.pushes.is_empty(), "targeted unsolicited push"):
		return
	await create_timer(0.35).timeout
	if not _check(a.pushes == [[44, "notice"]] and b.pushes.is_empty(), "target isolation A=1 B=0"):
		return
	print("PASS unsolicited push A=1 B=0")

	var initial := _request(a, 42)
	if not await _until(func(): return a.answers.has(initial), "read initial count"):
		return
	if not _check(a.answers[initial] == "0", "fresh server before fixture write"):
		return
	var write := _request(a, 43)
	if not await _until(func(): return not a.drops.is_empty(), "server deliberately closed"):
		return
	if not _check(write > 0 and a.drops[0][1].has(write) and not a.answers.has(write), "lost reply is unknown"):
		return
	if not _check(_connect(a, "localhost", cert), "manual reconnect"):
		return
	if not await _until(func(): return int(a.ready) == 2, "validated TLS after reconnect"):
		return
	var login_again := _request(a, 40, "demo-a")
	if not await _until(func(): return a.answers.has(login_again), "re-authenticate on new connection"):
		return
	var after := _request(a, 42)
	if not await _until(func(): return a.answers.has(after), "read after reconnect"):
		return
	await create_timer(0.25).timeout
	if not _check(a.answers[after] == "1" and not a.answers.has(write) and a.drops.size() == 1,
			"once only; no automatic request replay"):
		return
	print("PASS unknown=%d then re-authenticated and read count=1; no replay" % write)

	var wrong_name := _new_link()
	if not _check(_connect(wrong_name, "not-localhost.invalid", cert), "start wrong expected name"):
		return
	if not await _until(func(): return not wrong_name.drops.is_empty(), "reject wrong expected name"):
		return
	if not _check(int(wrong_name.ready) == 0 and wrong_name.drops[0][0] == "tls_error",
			"hostname must be verified"):
		return
	print("PASS trusted certificate with wrong name rejected")
	if not wrong_cert_path.is_empty():
		var wrong_cert := X509Certificate.new()
		if not _check(wrong_cert.load(wrong_cert_path) == OK, "load separate test certificate"):
			return
		var wrong_trust := _new_link()
		if not _check(_connect(wrong_trust, "localhost", wrong_cert), "start wrong trust"):
			return
		if not await _until(func(): return not wrong_trust.drops.is_empty(), "reject wrong certificate"):
			return
		if not _check(int(wrong_trust.ready) == 0 and wrong_trust.drops[0][0] == "tls_error",
				"only explicitly trusted local identity accepted"):
			return
		print("PASS correct name with unrelated trust certificate rejected")
	print("ANT_INTEGRATION_PASS")
	quit(0)

func _new_link() -> Dictionary:
	var node := Link.new()
	var item := {"node":node, "ready":0, "answers":{}, "pushes":[], "drops":[]}
	node.ready_for_requests.connect(func(): item.ready += 1)
	node.response.connect(func(id: int, _op: int, bytes: PackedByteArray):
		item.answers[id] = bytes.get_string_from_utf8())
	node.pushed.connect(func(op: int, bytes: PackedByteArray):
		item.pushes.append([op, bytes.get_string_from_utf8()]))
	node.disconnected.connect(func(reason: String, unknown: Array):
		item.drops.append([reason, unknown]))
	root.add_child(node)
	return item

func _connect(item: Dictionary, expected_name: String, trust: X509Certificate) -> bool:
	return item.node.connect_server("127.0.0.1", endpoint, expected_name, trust) == OK

func _request(item: Dictionary, op: int, data := "") -> int:
	return item.node.request(op, data.to_utf8_buffer())

func _check(ok: bool, label: String) -> bool:
	if not ok:
		printerr("FAIL ", label)
		quit(1)
	return ok

func _until(test: Callable, label: String, seconds := 4.0) -> bool:
	var deadline := Time.get_ticks_msec() + int(seconds * 1000)
	while not test.call() and Time.get_ticks_msec() < deadline:
		await process_frame
	return _check(test.call(), label)
