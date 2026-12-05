// An example problem document (ADR 0030 §4), shown on /developers and /developers/errors.
import { SITE } from '@/lib/site'

export const PROBLEM_EXAMPLE = `{
  "type": "${SITE}/developers/errors#unknown_parameter",
  "title": "Unknown query parameter",
  "status": 400,
  "detail": "This endpoint does not take \`foo\`.",
  "instance": "/v2/areas/LK11?foo=1",
  "code": "unknown_parameter",
  "request_id": "01JEX3…",
  "data_version": "20261123.2",
  "errors": [{
    "parameter": "foo",
    "message": "not a parameter of this endpoint",
    "valid": ["lang"],
    "did_you_mean": null
  }]
}`

/** The members of a problem document, in the order the errors page explains them. */
export const PROBLEM_FIELDS = ['type', 'title', 'status', 'detail', 'instance', 'code', 'request_id', 'errors'] as const
