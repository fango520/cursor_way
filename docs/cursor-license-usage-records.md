# Cursor Way remote usage records

The desktop client loads the usage-detail modal from the authorization server.
It must not use the local `history/usage.json` file as the source of truth.

## Endpoint

`POST http://cursor.vei1.com/api/cursor/v1/license/usage-records`

The endpoint must return the standard envelope:

```json
{"code":1,"msg":"success","data":{"items":[],"total":0,"page":1,"page_size":12,"summary":{"available":true,"request_count":0,"input_tokens":0,"output_tokens":0,"cache_read_tokens":0,"cache_write_tokens":0,"total_tokens":0,"cache_hit_rate":0,"total_cost":0}}}
```

The server must filter records by the supplied `license_token`. A token from a
different activation must never be able to read another card's records.

## Request

```json
{
  "license_token": "current-license-token",
  "device_id": "device-id",
  "page": 1,
  "page_size": 12,
  "start_time": "",
  "end_time": "",
  "request_id": "",
  "conversation_id": "",
  "runtime_model_id": "",
  "app_version": "1.0.4",
  "sign": "timestamp.signature"
}
```

The client signs these business parameters in this exact order:

`license_token:device_id:page:page_size:app_version:timestamp:secret`

The signature is HMAC-SHA256 using the shared secret and is valid for 60
seconds. The final value is `timestamp.hex_signature`.

## Response fields

`data.items` may use either snake_case or camelCase names. The client accepts
both forms.

```json
{
  "created_at": "2026-07-21T17:20:00+08:00",
  "kind": "provider_call",
  "status": "completed",
  "runtime_model_id": "claude-sonnet-4",
  "request_id": "req_xxx",
  "model_call_id": "call_xxx",
  "conversation_id": "conv_xxx",
  "input_tokens": 1200,
  "output_tokens": 340,
  "cache_read_tokens": 800,
  "cache_write_tokens": 0,
  "total_tokens": 1540,
  "usage_present": true
}
```

The endpoint may return `data` as a plain array for compatibility. In that
case the client treats the array as the current page and uses its length as
the total when no total is supplied.

`data.summary` is the source for the three compact statistics on the home
screen. The values are aggregated by the authorization server from the two
sub2api keys belonging to the current license. The client does not fall back
to local history when this summary is unavailable.

Each item may additionally include `provider`, `total_cost`, and `duration_ms`.
