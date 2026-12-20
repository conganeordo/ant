extends RefCounted
## Version 1 byte layout shared with the independent protocol implementation.
const VERSION := 1
const HEADER := 8
const MAX_FRAME := 65536

static func encode_request(opcode: int, id: int, data: PackedByteArray) -> PackedByteArray:
	var part := PackedByteArray()
	part.resize(12)
	_put_u32(part, 0, HEADER + data.size())
	part[4] = VERSION
	part[5] = 1
	part[6] = opcode >> 8
	part[7] = opcode & 255
	_put_u32(part, 8, id)
	part.append_array(data)
	return part

static func _put_u32(out: PackedByteArray, pos: int, value: int) -> void:
	for i in range(4):
		out[pos + i] = (value >> (24 - i * 8)) & 255

static func get_u32(bytes: PackedByteArray, pos: int) -> int:
	var val := 0
	for i in range(4):
		val = (val << 8) | int(bytes[pos + i])
	return val
