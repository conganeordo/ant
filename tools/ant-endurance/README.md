# TLS 连接检查

在 Linux 上准备 Rust 和 Python 3：

```sh
bash tools/ant-endurance/run.sh smoke /tmp/ant-smoke.jsonl
bash tools/ant-endurance/run.sh endurance /tmp/ant-endurance.jsonl
```

GitHub Actions 只运行 8 连接、每档 10 秒的 smoke。64 连接、每档 3 分钟的耐久对照手动运行。

两档都通过标准 TLS 验证，使用临时本机身份与合成输入。闭环每条连接最多有 1 笔未确认请求；多笔档最多 4 笔，包含错开的短突发。JSONL 保存逐秒响应延迟、队列采样、RSS 和错误。它用于比较本机测试，不用于估算公网容量。
