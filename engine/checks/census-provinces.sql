-- Run with psql --csv -v ON_ERROR_STOP=1 -f engine/checks/census-provinces.sql
-- Check the published roll-up and any pending revision against its pinned
-- inputs. Require 216 matches per version (24 measures x 9 provinces).
-- Use district p-code prefixes independently of the hierarchy used by the
-- recipe. National sums alone cannot detect transfers between provinces.
WITH versions AS (
    SELECT v.id, v.dsv, v.status, d.key, v.seq
    FROM data.dataset_versions v
    JOIN catalog.datasets d ON d.id = v.dataset_id
    WHERE v.dataset_id = 'derived-census-2024-rollups'
      AND v.status IN ('published', 'in_review', 'approved')
), counts AS (
    SELECT v.id, left(u.code, 3) AS province, i.id AS measure, ds.dims,
           sum(o.value) AS expected, count(DISTINCT u.code) AS districts
    FROM versions v
    JOIN data.version_inputs x ON x.version_id = v.id
    JOIN data.dataset_versions src ON src.id = x.input_version_id
    JOIN catalog.datasets d ON d.id = src.dataset_id
    JOIN data.observations o ON o.dataset_key = d.key AND src.seq BETWEEN o.vfrom AND o.vto
    JOIN catalog.indicators i ON i.key = o.indicator_key
    JOIN catalog.dim_sets ds ON ds.key = o.dims_key
    JOIN geo.units u ON u.key = o.geo_key
    WHERE o.geo_level = 2 AND o.value IS NOT NULL AND i.id IN (
        'census24.pop_total', 'census24.pop_age_sex',
        'census24.pop_by_ethnicity', 'census24.pop_by_religion'
    )
    GROUP BY v.id, left(u.code, 3), i.id, ds.dims
), expected AS (
    SELECT * FROM counts
    UNION ALL
    SELECT m.id, m.province, 'census24.sex_ratio', '',
           m.expected / nullif(f.expected, 0) * 100, least(m.districts, f.districts)
    FROM counts m JOIN counts f USING (id, province, measure)
    WHERE m.measure = 'census24.pop_total' AND m.dims = 'sex=male' AND f.dims = 'sex=female'
), actual AS (
    SELECT v.id, u.code AS province, substr(i.id, 8) AS measure, ds.dims, o.value
    FROM versions v
    JOIN data.observations o ON o.dataset_key = v.key AND v.seq BETWEEN o.vfrom AND o.vto
    JOIN catalog.indicators i ON i.key = o.indicator_key
    JOIN catalog.dim_sets ds ON ds.key = o.dims_key
    JOIN geo.units u ON u.key = o.geo_key
    -- Staging records closures separately until the release transaction.
    WHERE NOT EXISTS (
        SELECT 1 FROM data.version_closes c WHERE c.version_id = v.id AND c.obs_id = o.obs_id
    )
)
SELECT v.dsv, v.status, province, measure, dims, a.value, e.expected,
       coalesce(abs(a.value - e.expected) < 1e-8 AND e.districts = (
           SELECT count(*) FROM geo.units u WHERE u.level = 2 AND left(u.code, 3) = province
       ), false) AS matches
FROM actual a FULL JOIN expected e USING (id, province, measure, dims)
JOIN versions v USING (id)
ORDER BY v.dsv, province, measure, dims;
