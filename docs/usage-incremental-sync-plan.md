# 授权服务器用量增量接口开发指引

## 1. 开发范围

本文只针对授权服务器在现有接口基础上增加“用量增量获取”分支，不涉及首页改版，也不改变授权额度、模型配置和卡密校验接口。

现有接口：

```text
POST /api/cursor/v1/license/usage-records
```

现有客户端每 3 分钟会执行一次授权同步，并在 `refreshUsage=true` 时调用该接口。当前实现从 `page=1` 开始分页，直到拿完全部历史记录，再重建本地 usage 快照。已有 500 条记录的卡密会被反复下载 500 条。

本次服务端改造的目标：

- 首次使用或本地没有同步水位时，允许完整快照。
- 正常的 3 分钟轮询必须携带上次成功同步的水位，只返回水位之后的增量。
- 增量分支不能因为 `page`、`total` 或默认参数而回退到全量。
- 水位无效、数据断档或快照版本变化时，明确返回 `reset_required`，由客户端单独发起一次快照。

## 2. 现有接口兼容规则

外层响应格式保持不变：

```json
{
  "code": 1,
  "msg": "success",
  "data": {}
}
```

旧客户端不传 `sync_mode` 时，继续走原来的分页全量查询逻辑。新分支必须通过显式的 `sync_mode` 区分：

| `sync_mode` | 用途 | 是否允许返回历史全量 |
| --- | --- | --- |
| 缺省 | 旧客户端兼容 | 是，保持原行为 |
| `snapshot` | 首次初始化或重建缓存 | 是 |
| `incremental` | 正常 3 分钟轮询 | 否，只能返回增量 |

重要要求：`sync_mode=incremental` 时，服务端禁止把请求转换成旧的“从第 1 页开始分页”逻辑。

## 3. 服务端数据基础

### 3.1 为每张卡密维护单调递增变更序号

服务端需要为每张卡密维护一个严格递增的 `change_seq`，作为增量同步水位。

要求：

1. 序号在单张卡密范围内严格递增。
2. 序号不能复用、回退或跳回旧值。
3. 首次启用功能时，为历史记录按稳定顺序补齐序号。
4. 新增记录分配新序号。
5. 如果已发布记录会被修正，修正也必须产生一条新的变更序号。
6. 删除或撤销记录不能物理删除变更历史，应产生 `op=delete` 的变更事件，或者触发快照重建。

推荐的最小变更表结构：

```text
usage_change_log
  id                  bigint primary key
  license_id          bigint/indexed
  change_seq          bigint/indexed
  event_id            varchar/indexed
  record_version      int
  op                  varchar       -- upsert | delete
  record_payload      json
  changed_at          datetime
```

查询增量时使用：

```sql
WHERE license_id = :license_id
  AND change_seq > :after_seq
ORDER BY change_seq ASC
LIMIT :limit
```

`event_id` 是业务记录的稳定 ID；`change_seq` 是同步用的变更序号，两者不能混用。

### 3.2 快照版本

每次完整数据集建立一个 `snapshot_id`，例如：

```text
2026-07-29T15:00:00Z-8f1c
```

当历史数据重建、序号空间重置、数据迁移或无法保证连续增量时，生成新的 `snapshot_id`。客户端携带旧 `snapshot_id` 时，服务端返回 `reset_required=true`，不能直接返回一部分看似正常的增量。

## 4. 请求参数

### 4.1 快照请求

首次初始化或收到 `reset_required` 后，客户端发送：

```json
{
  "license_token": "...",
  "device_id": "...",
  "sync_mode": "snapshot",
  "after_seq": 0,
  "snapshot_id": "",
  "page": 1,
  "page_size": 100,
  "app_version": "1.0.4",
  "sign": "..."
}
```

快照分支可以继续使用原有 `page/page_size` 分页，但需要在响应中返回统一的 `sync` 元数据。客户端只有在所有快照页成功完成后，才保存最终水位。

### 4.2 增量请求

正常 3 分钟轮询发送：

```json
{
  "license_token": "...",
  "device_id": "...",
  "sync_mode": "incremental",
  "after_seq": 500,
  "snapshot_id": "2026-07-29T15:00:00Z-8f1c",
  "page_size": 100,
  "app_version": "1.0.4",
  "sign": "..."
}
```

字段要求：

| 字段 | 要求 |
| --- | --- |
| `license_token` | 当前卡密，按现有授权校验处理 |
| `device_id` | 按现有设备绑定校验处理 |
| `sync_mode` | 必须是 `incremental` |
| `after_seq` | 客户端最后一次成功落盘的 `change_seq`，必须存在且大于等于 0 |
| `snapshot_id` | 客户端最近一次成功快照的 ID，必须与当前数据集匹配 |
| `page_size` | 本批最大记录数，建议默认 100，服务端限制最大值 |
| `page` | 增量分支忽略，不用于从第 1 页开始查询 |

增量请求禁止依赖 `start_time`/`end_time` 作为主水位。时间筛选可保留为兼容字段，但增量分支中应要求为空；否则返回参数错误。

### 4.3 签名

现有旧分支签名保持不变。增量分支的签名必须覆盖水位和模式，至少包含：

```text
license_token
device_id
sync_mode
after_seq
snapshot_id
page_size
app_version
timestamp
secret
```

建议规范化为固定顺序后使用 HMAC。服务端验签失败直接返回错误，不能降级成旧的全量查询。

## 5. 增量响应

### 5.1 正常增量响应

```json
{
  "items": [
    {
      "event_id": "req_501",
      "change_seq": 501,
      "record_version": 1,
      "op": "upsert",
      "created_at": "2026-07-29T15:02:11.123Z",
      "updated_at": "2026-07-29T15:02:11.123Z",
      "kind": "provider_call",
      "status": "completed",
      "runtime_model_id": "gpt-4.1",
      "request_id": "request-501",
      "model_call_id": "call-501",
      "conversation_id": "conversation-1",
      "input_tokens": 100,
      "output_tokens": 30,
      "cache_read_tokens": 20,
      "cache_write_tokens": 0,
      "total_tokens": 150,
      "usage_present": true
    }
  ],
  "total": 501,
  "page": 1,
  "page_size": 100,
  "summary": {
    "available": true,
    "request_count": 501,
    "input_tokens": 50100,
    "output_tokens": 15030,
    "cache_read_tokens": 2000,
    "cache_write_tokens": 0,
    "total_tokens": 75130,
    "cache_hit_rate": 0.038,
    "total_cost": 0
  },
  "sync": {
    "mode": "incremental",
    "snapshot_id": "2026-07-29T15:00:00Z-8f1c",
    "from_seq": 500,
    "to_seq": 501,
    "server_max_seq": 501,
    "delta_count": 1,
    "has_more": false,
    "reset_required": false
  }
}
```

字段语义：

- `items`：只允许包含 `change_seq > after_seq` 的变更记录。
- `total`：当前卡密的权威总记录数，不表示本批增量数量。
- `summary`：当前卡密的权威累计汇总，用于校验，不用于触发历史分页。
- `from_seq`：本次请求收到的 `after_seq`。
- `to_seq`：本批最后一条变更的 `change_seq`；没有增量时等于 `from_seq`。
- `server_max_seq`：服务端当前最大变更序号。
- `delta_count`：本批实际返回的增量条数。
- `has_more`：本批后是否还有 `change_seq` 更大的变更。

### 5.2 没有新增时的响应

没有新增时必须返回空数组，不能返回最近记录，也不能返回第 1 页历史：

```json
{
  "items": [],
  "total": 500,
  "sync": {
    "mode": "incremental",
    "from_seq": 500,
    "to_seq": 500,
    "server_max_seq": 500,
    "delta_count": 0,
    "has_more": false,
    "reset_required": false
  }
}
```

这就是正常的 3 分钟“无变化”结果，响应体不应包含 500 条历史数据。

### 5.3 超过批大小时的响应

例如客户端水位为 500，服务端新增 250 条，`page_size=100`：

1. 第一次返回序号 501-600，`has_more=true`。
2. 客户端用 `after_seq=600` 发下一次增量请求。
3. 第二次返回 601-700，`has_more=true`。
4. 第三次返回 701-750，`has_more=false`。

后续请求仍然是增量请求，不使用 `page=1/page=2` 的历史分页语义。

## 6. 必须返回 reset 的情况

以下情况返回业务成功但 `sync.reset_required=true`，不要伪装成普通空增量：

```json
{
  "items": [],
  "sync": {
    "mode": "incremental",
    "reset_required": true,
    "reset_reason": "sequence_gap",
    "snapshot_id": "2026-07-29T16:00:00Z-new"
  }
}
```

推荐的 `reset_reason`：

- `missing_cursor`：增量请求缺少 `after_seq` 或 `snapshot_id`。
- `snapshot_mismatch`：客户端快照版本与当前服务端数据集不一致。
- `sequence_gap`：请求水位早于服务端保留的最小增量水位。
- `history_rebuilt`：历史数据被重建或迁移。
- `cursor_expired`：服务端变更日志已超过保留窗口。

其中 `missing_cursor` 建议直接返回 HTTP 400/业务错误，不要自动执行全量；其他 reset 场景可返回业务成功和 `reset_required=true`，由客户端明确发起 `sync_mode=snapshot`。

## 7. 3 分钟轮询的强制保证

### 7.1 服务端不得隐式全量

增量分支必须满足以下硬规则：

1. `sync_mode=incremental` 且缺少 `after_seq`：返回参数错误。
2. `sync_mode=incremental` 且缺少 `snapshot_id`：返回参数错误。
3. `sync_mode=incremental` 时忽略 `page`，禁止执行 `page=1` 的旧查询。
4. `sync_mode=incremental` 时只允许查询 `change_seq > after_seq`。
5. 无增量时返回 `items=[]`，禁止填充最近一页历史记录。
6. 任何验签失败、卡密不匹配或设备不匹配都直接失败，禁止降级全量。
7. 只有 `sync_mode=snapshot` 才允许读取完整历史。

### 7.2 客户端调用契约

服务端无法从一个不带水位的旧请求中推断客户端已经同步到哪里。因此客户端配合要求必须写入接口契约：

- 首次初始化：`sync_mode=snapshot`。
- 快照成功后保存服务端返回的 `snapshot_id` 和 `to_seq/server_max_seq`。
- 每次 3 分钟请求：`sync_mode=incremental`，传入本地保存的 `after_seq` 和 `snapshot_id`。
- 增量成功落盘后才推进 `after_seq`。
- 服务端返回 `reset_required` 后，才允许再次发送 `sync_mode=snapshot`。

如果客户端未传 `sync_mode`，服务端只能按旧客户端处理；要实现“每 3 分钟必为增量”，发布新版客户端时必须确保定时刷新路径发送 `sync_mode=incremental`。

## 8. 服务端实现伪代码

```text
handleUsageRecords(request):
    validateLicenseAndDevice(request)

    mode = request.sync_mode or "legacy"

    if mode == "legacy":
        return existingFullPagination(request)

    if mode == "snapshot":
        validateSnapshotRequest(request)
        page = readFullSnapshotPage(request.page, request.page_size)
        return page + syncMetadata(mode="snapshot", ...)

    if mode != "incremental":
        return invalid_sync_mode

    validateIncrementalSignature(request)
    if request.after_seq is missing:
        return invalid_incremental_cursor
    if request.snapshot_id is missing:
        return invalid_incremental_cursor

    currentSnapshot = getCurrentSnapshot(request.license)
    if request.snapshot_id != currentSnapshot.id:
        return reset_required("snapshot_mismatch")

    minSeq = getMinRetainedChangeSeq(request.license)
    if request.after_seq < minSeq - 1:
        return reset_required("cursor_expired")

    changes = queryChangeLog(
        license=request.license,
        change_seq_gt=request.after_seq,
        limit=clamp(request.page_size),
        order="asc",
    )

    return buildIncrementalResponse(
        items=changes,
        from_seq=request.after_seq,
        to_seq=lastSeq(changes, request.after_seq),
        server_max_seq=getMaxSeq(request.license),
        has_more=existsChangeAfter(lastSeq(changes, request.after_seq)),
        reset_required=false,
    )
```

## 9. 500 条已有记录的验收结果

### 首次新电脑

```text
客户端没有本地水位
  -> sync_mode=snapshot
  -> 服务端返回 500 条历史记录
  -> 最终 snapshot_id=S1，server_max_seq=500
```

### 后续 3 分钟无新增

```text
客户端 after_seq=500，snapshot_id=S1
  -> sync_mode=incremental
  -> 服务端查询 change_seq > 500
  -> 返回 items=[]
  -> 不返回旧的 500 条
```

### 后续新增 2 条

```text
客户端 after_seq=500，snapshot_id=S1
  -> sync_mode=incremental
  -> 只返回 change_seq=501、502
  -> to_seq=502
```

### 水位过期

```text
客户端 after_seq=10，服务端最小保留序号为 100
  -> sync_mode=incremental
  -> reset_required=true, reset_reason=cursor_expired
  -> 客户端另发 sync_mode=snapshot
```

## 10. 服务端测试清单

必须覆盖：

- `sync_mode=incremental` 缺少 `after_seq` 时返回参数错误，不执行全量。
- `sync_mode=incremental` 缺少 `snapshot_id` 时返回参数错误，不执行全量。
- `after_seq=500` 且总记录为 500 时返回 `items=[]`。
- `after_seq=500` 且新增 1 条时只返回 1 条。
- 新增超过 `page_size` 时按 `has_more` 连续获取，序号无重复、无遗漏。
- 相同 `after_seq` 重试时返回相同结果，便于客户端幂等重试。
- `snapshot_id` 不匹配时返回 `reset_required`，不返回部分增量。
- 水位早于保留窗口时返回 `cursor_expired`。
- 增量分支不受 `page=1` 影响，不读取旧分页首屏。
- 签名覆盖 `sync_mode/after_seq/snapshot_id/page_size`，篡改任一字段都失败。
- 旧客户端不传 `sync_mode` 时，旧分页接口行为不变。

## 11. 推荐上线顺序

1. 为历史用量记录补齐稳定 `event_id` 和 `change_seq`。
2. 建立 `usage_change_log` 或等价的增量变更表，并保留足够的变更窗口。
3. 在原 `/license/usage-records` 增加 `snapshot` 和 `incremental` 分支。
4. 先在服务端记录增量命中率、全量命中率和 reset 原因，不立即删除旧分支。
5. 客户端切换 3 分钟轮询为 `sync_mode=incremental`。
6. 验证稳定运行后，再考虑限制高频旧式全量请求。
