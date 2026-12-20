class_name AuthorityLink
extends Node
## TCP+TLS and a versioned binary envelope. No game rules or payload encoding.

signal ready_for_requests
signal response(id: int, opcode: int, data: PackedByteArray)
signal request_error(id: int, opcode: int, code: String)
signal pushed(opcode: int, data: PackedByteArray)
signal disconnected(reason: String, unknown_ids: Array)

const Wire = preload("res://addons/authoritative_link/internal/wire.gd")
const VERSION := Wire.VERSION
const HEADER := Wire.HEADER
const MAX_FRAME := Wire.MAX_FRAME
const MAX_QUEUE := 262144
const MAX_PENDING := 24
const CONNECT_MS := 8000
const REQUEST_MS := 12000

enum Phase { DOWN, TCP, TLS, HELLO, READY }
var phase: Phase = Phase.DOWN
## Why the most recent request() returned 0, or empty on success.
var last_rejection := ""
var _tcp: StreamPeerTCP
var _tls: StreamPeerTLS
var _target_name: String
var _options: TLSOptions
var _deadline: int
var _tx := PackedByteArray()
var _rx := PackedByteArray()
var _pending: Dictionary = {}
var _next_id := 1
var _hello_id := 0

func connect_server(host: String, port: int, expected_name: String, trusted_cert: X509Certificate = null) -> Error:
	if phase != Phase.DOWN or expected_name.is_empty() or port < 1 or port > 65535:
		return ERR_INVALID_PARAMETER
	_target_name = expected_name
	_options = TLSOptions.client(trusted_cert)
	_tcp = StreamPeerTCP.new()
	var result := _tcp.connect_to_host(host, port)
	if result != OK:
		_tcp = null
		return result
	_tcp.set_no_delay(true)
	phase = Phase.TCP
	_deadline = Time.get_ticks_msec() + CONNECT_MS
	return OK

func close_link() -> void:
	_drop("closed")

func request(opcode: int, data: PackedByteArray = PackedByteArray()) -> int:
	last_rejection = ""
	if phase != Phase.READY:
		last_rejection = "not_ready"
		return 0
	if opcode < 1 or opcode > 65535:
		last_rejection = "invalid_opcode"
		return 0
	return _queue(opcode, data)

## Stops waiting locally; the operation may still complete on the server.
func cancel_wait(id: int) -> bool:
	if phase != Phase.READY or not _pending.has(id) or bool(_pending[id][2]):
		return false
	_pending[id][2] = true # Keep the slot until its reply arrives or the connection closes.
	return true

func _queue(opcode: int, data: PackedByteArray) -> int:
	if data.size() > MAX_FRAME - HEADER:
		last_rejection = "payload_too_large"
		return 0
	if _pending.size() >= MAX_PENDING or _tx.size() + data.size() + HEADER + 4 > MAX_QUEUE:
		last_rejection = "queue_full"
		return 0
	var id := _next_id
	while _pending.has(id):
		id = id % 4294967295 + 1
	_next_id = id % 4294967295 + 1
	_tx.append_array(Wire.encode_request(opcode, id, data))
	_pending[id] = [opcode, Time.get_ticks_msec() + REQUEST_MS, false]
	return id

func _process(_dt: float) -> void:
	if phase == Phase.DOWN:
		return
	var now := Time.get_ticks_msec()
	if phase != Phase.READY and now >= _deadline:
		_drop("connect_timeout")
		return
	if phase == Phase.TCP:
		if _tcp.poll() != OK or _tcp.get_status() == StreamPeerTCP.STATUS_ERROR:
			_drop("tcp_error")
		elif _tcp.get_status() == StreamPeerTCP.STATUS_CONNECTED:
			_tls = StreamPeerTLS.new()
			phase = Phase.TLS
			if _tls.connect_to_stream(_tcp, _target_name, _options) != OK:
				_drop("tls_error")
		return
	_tls.poll()
	var status := _tls.get_status()
	if status == StreamPeerTLS.STATUS_HANDSHAKING:
		return
	if status != StreamPeerTLS.STATUS_CONNECTED:
		_drop("tls_error" if phase == Phase.TLS else "remote_closed")
		return
	if phase == Phase.TLS:
		phase = Phase.HELLO
		_hello_id = _queue(0, PackedByteArray())
	if not _tx.is_empty():
		var sent := _tls.put_partial_data(_tx)
		if int(sent[0]) != OK:
			_drop("send_failed")
			return
		_tx = _tx.slice(int(sent[1]))
	var available := mini(_tls.get_available_bytes(), MAX_FRAME + 4)
	if available > 0:
		var read := _tls.get_partial_data(available)
		if int(read[0]) != OK:
			_drop("receive_failed")
			return
		_rx.append_array(read[1])
		_parse()
		if phase == Phase.DOWN:
			return
	for value: Array in _pending.values():
		if now >= int(value[1]):
			# Close rather than guess which pending operations completed.
			_drop("request_timeout")
			return

func _parse() -> void:
	var cursor := 0
	while _rx.size() - cursor >= 4:
		var n := Wire.get_u32(_rx, cursor)
		if n < HEADER or n > MAX_FRAME:
			_drop("frame_length")
			return
		var end := cursor + n + 4
		if _rx.size() < end:
			break
		var version := int(_rx[cursor + 4])
		var kind := int(_rx[cursor + 5])
		var op := (int(_rx[cursor + 6]) << 8) | int(_rx[cursor + 7])
		var id := Wire.get_u32(_rx, cursor + 8)
		var data := _rx.slice(cursor + 12, end)
		cursor = end
		if version != VERSION:
			_drop("protocol_version")
			return
		if kind == 4 and id == 0 and phase == Phase.READY:
			pushed.emit(op, data)
		elif kind in [2, 3] and _pending.has(id) and int(_pending[id][0]) == op:
			var cancelled := bool(_pending[id][2])
			_pending.erase(id)
			if cancelled:
				continue
			if phase == Phase.HELLO:
				if kind != 2 or id != _hello_id or not data.is_empty():
					_drop("invalid_hello")
					return
				phase = Phase.READY
				ready_for_requests.emit()
			elif kind == 2:
				response.emit(id, op, data)
			else:
				request_error.emit(id, op, data.get_string_from_utf8())
		else:
			_drop("invalid_message")
			return
		if phase not in [Phase.READY, Phase.HELLO]:
			return
	if cursor > 0:
		_rx = _rx.slice(cursor)

func _drop(reason: String) -> void:
	if phase == Phase.DOWN:
		return
	var unknown: Array[int] = []
	for id: int in _pending:
		if id != _hello_id and not bool(_pending[id][2]):
			unknown.append(id)
	phase = Phase.DOWN
	if _tls != null:
		_tls.disconnect_from_stream()
	if _tcp != null:
		_tcp.disconnect_from_host()
	_tls = null
	_tcp = null
	_options = null
	_pending.clear()
	_rx.clear()
	_tx.clear()
	_hello_id = 0
	disconnected.emit(reason, unknown)
