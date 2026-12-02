{{- define "hearth.name" -}}{{ .Release.Name }}{{- end -}}

{{- define "hearth.labels" -}}
app.kubernetes.io/name: hearth
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{- define "hearth.tag" -}}{{ .Values.image.tag | default .Chart.AppVersion }}{{- end -}}

{{- define "hearth.image" -}}
{{ .root.Values.image.registry }}/{{ .name }}:{{ include "hearth.tag" .root }}
{{- end -}}

{{/* Bundled Redis password: generated once, then reused from the existing Secret. */}}
{{- define "hearth.redisPassword" -}}
{{- $existing := lookup "v1" "Secret" .Release.Namespace (printf "%s-redis" (include "hearth.name" .)) -}}
{{- if $existing -}}{{ index $existing.data "password" | b64dec }}{{- else -}}{{ randAlphaNum 40 }}{{- end -}}
{{- end -}}

{{- define "hearth.redisUrl" -}}
{{- if .Values.redis.enabled -}}
redis://:{{ .redisPassword }}@{{ include "hearth.name" . }}-redis:6379
{{- else -}}
{{ required "redis.url is required when redis.enabled is false" .Values.redis.url }}
{{- end -}}
{{- end -}}

{{- define "hearth.s3Endpoint" -}}
{{- if .Values.storage.bundled.enabled -}}
http://{{ include "hearth.name" . }}-s3:8333
{{- else -}}
{{ .Values.storage.s3.endpoint }}
{{- end -}}
{{- end -}}

{{/* Bundled S3 store credentials: generated once, then reused from the existing Secret. */}}
{{- define "hearth.s3Creds" -}}
{{- $name := printf "%s-s3" (include "hearth.name" .) -}}
{{- $existing := lookup "v1" "Secret" .Release.Namespace $name -}}
{{- if $existing -}}
user: {{ index $existing.data "AWS_ACCESS_KEY_ID" | b64dec }}
password: {{ index $existing.data "AWS_SECRET_ACCESS_KEY" | b64dec }}
{{- else -}}
user: hearth
password: {{ randAlphaNum 40 }}
{{- end -}}
{{- end -}}

{{/* Telemetry settings for the gateway and the operator (which passes them to browser pods). */}}
{{- define "hearth.telemetryEnv" -}}
- { name: HEARTH_TELEMETRY, value: {{ ternary "on" "off" (.Values.telemetry.enabled | default false) | quote }} }
{{- if .Values.telemetry.dsn }}
- { name: HEARTH_SENTRY_DSN, value: {{ .Values.telemetry.dsn | quote }} }
{{- end }}
- { name: HEARTH_TELEMETRY_TRACES_SAMPLE_RATE, value: {{ .Values.telemetry.tracesSampleRate | quote }} }
- { name: HEARTH_TELEMETRY_ENVIRONMENT, value: {{ .Values.telemetry.environment | quote }} }
- { name: HEARTH_TELEMETRY_SNAPSHOT_SECS, value: {{ .Values.telemetry.snapshotSeconds | quote }} }
{{- with .Values.telemetry.organization }}
- { name: HEARTH_TELEMETRY_ORG, value: {{ . | quote }} }
{{- end }}
{{- with .Values.telemetry.contact }}
- { name: HEARTH_TELEMETRY_CONTACT, value: {{ . | quote }} }
{{- end }}
{{- if and .Values.gateway.ingress.enabled .Values.gateway.ingress.host }}
- { name: HEARTH_TELEMETRY_FARM_HOST, value: {{ .Values.gateway.ingress.host | quote }} }
{{- end }}
{{- end }}
