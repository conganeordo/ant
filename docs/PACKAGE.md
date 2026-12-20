# Ant · Godot / Rust 接入包

Ant 通过 TCP + TLS 连接 Godot 和独立 Rust 服务，支持二进制请求、应答和定向推送。身份、权限、状态和重试策略由游戏宿主管理。

准备 Godot 4.8、Rust 1.100.1 和 C 编译工具链。Rust 示例使用随包的锁文件，首次构建会下载依赖。代码采用 [MIT](../LICENSE)。消息格式见 [线协议](./PROTOCOL.md)。

## 1. 启动本机 Echo

在解包目录打开终端：

```sh
cargo run --locked --manifest-path examples/rust-echo/Cargo.toml -- cert ../AntLocalTls
cargo run --locked --manifest-path examples/rust-echo/Cargo.toml -- serve ../AntLocalTls 7443
```

`cert` 只需运行一次。看到 `READY 7443` 就能连接。示例只监听本机：TCP 地址是 `127.0.0.1`，证书名称是 `localhost`。Godot 仅需 `localhost.pem`，私钥 `localhost.key` 留在服务端。`AntLocalTls` 应放在 Git 仓库之外；这套证书只用于本机。

## 2. 在空白 Godot 工程试装

1. 新建 Godot 工程，把包内 `addons/authoritative_link/` 拷到新工程的 `addons/`。
2. 把 `examples/godot-smoke/ant_smoke.gd` 拷到新工程根目录。
3. 运行下列命令，把工程和证书路径换成你自己的绝对路径：

```sh
godot --headless --path "<Godot 工程目录>" --script res://ant_smoke.gd -- --port=7443 "--cert=<证书目录>/localhost.pem"
```

看到 `ANT_INTEGRATION_PASS`，表示已走通 TLS、请求应答、只给指定连接的推送，以及写操作断线后不重发。试验会在收到写请求后故意丢掉应答；Godot 会报结果未知，手动重连后能读到那次写入。要重跑，先重启示例服务。也可生成第二套证书，通过 `--wrong-cert=` 检查错误信任会被拒绝。

## 3. 接到自己的游戏

- Godot 侧实例化 `AuthorityLink`，加入节点树，连接就绪后调用 `request(opcode, bytes)`。用对应的 ID 处理应答、错误和断线的 `unknown_ids`。
- Rust 侧可在独立 Cargo 工程中用 `godot_game_gateway = { package = "ant", path = "../Ant/rust" }` 引用包内库。调整路径，参考 Echo 的 `Handler` 按连接认证、逐请求授权。
- `unknown_ids` 表示还没收到确认，不代表服务端没有执行。先重新认证并查询当前状态，再由游戏决定是否重试。生产环境使用自己的标准 TLS 证书和信任配置。
