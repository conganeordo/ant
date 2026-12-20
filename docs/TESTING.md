# 测试

先准备 Rust（已用 1.100.1 验证）、Godot 4.8 和 Windows PowerShell 7。脚本只在本机启动示例服务，使用单独生成的测试证书与合成数据。

```powershell
cargo test --locked --manifest-path rust/Cargo.toml --features local-tls
./tools/Test-Standalone.ps1 -Godot "/path/to/godot"
./tools/Test-WeakNet.ps1 -Godot "/path/to/godot"
```

- Rust 测试涵盖连接结束、请求行为、推送授权和有界队列。
- Standalone 用独立 Godot 工程验证 TCP/TLS、请求/应答与定向推送。链路没有请求在途时，只有授权的连接会收到主动推送。
- WeakNet 验证延迟、抖动与静默下的断线行为，详见 [弱网测试](WEAKNET.md)。

局部测试用于复核行为，不用于推算公网延迟和服务器容量。
[GitHub Actions](https://github.com/conganeordo/ant/actions/workflows/verify.yml) 会在 PR 上跑短连接测试，并把打包后的 ZIP 装进独立 Godot 和 Rust 工程。长时间对照见 [TLS 连接检查](../tools/ant-endurance/README.md)。
