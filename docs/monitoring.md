# Monitoring

The long-running programs, `virtax-control`, `virtax-worker`, `virtax-storage`, `virtax-ingress` and `virtax-console`, can send traces, metrics and logs to an OpenTelemetry collector over OTLP. Each virtual machine monitor hands its traces and logs to its worker, which sends them on. `vx`, the installer and init inside a machine send nothing.

## Turning it on

With `virtax-install`, add `[cluster.telemetry]` to `cluster.toml`, and run `virtax-install up` again. Control nodes with the consoles beside them, workers with their storage servers, and ingress nodes then send to the collector:

```toml
[cluster.telemetry]
endpoint = "https://otel.example.com:4317"
protocol = "grpc"
headers = { Authorization = "Bearer example-token" }
sample = 0.25
resource = { "deployment.environment.name" = "production" }
```

| Setting | Default | What it is |
|---|---|---|
| `endpoint` | none | the collector's base URL, `http://` or `https://`; nothing is sent without one |
| `protocol` | `"grpc"` | `"grpc"` for OTLP over gRPC, or `"http"` for OTLP over HTTP, sent to `/v1/traces`, `/v1/metrics` and `/v1/logs` under the endpoint |
| `headers` | none | headers sent with every export, such as a token; they are never logged |
| `traces`, `metrics`, `logs` | `true` | whether each is sent |
| `sample` | `1` | the share of traces kept, from 0 to 1 |
| `metrics_every` | `30` | seconds between metric exports |
| `resource` | none | attributes added to everything sent |

A program whose telemetry settings are wrong does not start. Once it runs, a collector that is down never holds it up: it warns on standard error and drops what it cannot send.

The standard OpenTelemetry variables, set in a program's environment, override these settings: `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_PROTOCOL` (`grpc` or `http/protobuf`), `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_TRACES_EXPORTER`, `OTEL_METRICS_EXPORTER` and `OTEL_LOGS_EXPORTER` (`otlp` or `none`), `OTEL_TRACES_SAMPLER` and `OTEL_TRACES_SAMPLER_ARG`, `OTEL_METRIC_EXPORT_INTERVAL` (in milliseconds), `OTEL_RESOURCE_ATTRIBUTES`, and `OTEL_SDK_DISABLED=true` to send nothing.

Everything sent carries `service.name` (the program, such as `virtax-worker`), `service.version` and `virtax.node.name`, the node it runs on. Logs also go to standard error, and `VIRTAX_LOG` picks which, such as `VIRTAX_LOG=info` or `VIRTAX_LOG=debug`.

Every node hands what reads the cluster's state a copy of the state it applied, and brings a copy it gets back up to date by applying again the changes it lacks. `virtax.raft.copy.brought_up` counts the copies brought up to date, and `virtax.raft.copy.copied` the times the state was copied whole instead. `virtax.raft.copy.differed` counts the copies that, brought up to date, were found to differ from the state the same changes made the first time. That means applying a change does not end the same way twice, so two nodes could disagree as well: the node logs it as an error, copies the state whole, and brings no copy up to date again until it is started again. It should stay at zero.

Every node finds a place of the pool in its copy of the state through a map of where each place is first listed. `virtax.raft.places.first_missed` counts the times that map named another place: the node then reads every place to find it, and logs it as an error with the volume and where the place lies. It should stay at zero.

## Dashboards

The repository has four Grafana dashboards for what virtax sends, in `monitoring/dashboards`:

| Dashboard | UID | What it shows |
|---|---|---|
| [virtax-overview.json](../monitoring/dashboards/virtax-overview.json) | `virtax-overview` | the cluster at a glance: workers and control nodes, how machines start, stop, move and hibernate and how long it takes, the API's calls, and errors in the logs |
| [virtax-storage-pool.json](../monitoring/dashboards/virtax-storage-pool.json) | `virtax-storage-pool` | the pool: how much is used, held and free, each worker's share, the writes a worker has not pushed to the pool yet, and reads and writes to the pool with their latency and errors |
| [virtax-compute-pressure.json](../monitoring/dashboards/virtax-compute-pressure.json) | `virtax-compute-pressure` | each worker's processors and memory: pressure stalls, memory given to machines against memory in use and the worker's own, memory put away and the room left for it, its root disk, and moves and hibernations |
| [virtax-ingress-edge.json](../monitoring/dashboards/virtax-ingress-edge.json) | `virtax-ingress-edge` | the ingress nodes: connections through hosts and gateways, HTTP requests with their status and latency, DNS queries, certificates and the days until the first runs out, and how full the ranges are |

They expect three Grafana data sources, with these UIDs:

- `prometheus`: Prometheus taking OTLP metrics, with exemplars linked to Tempo.
- `loki`: Loki, with the labels `service_name` and `virtax_node_name`.
- `tempo`: Tempo, for traces reached from exemplars and from the `trace_id` of log lines.
