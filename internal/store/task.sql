-- Both engines use this query. Rust substitutes its restricted view for memories.
WITH selected AS (
 (SELECT kind,id,workspace_id,title,content,source,revision,updated_at,
         ts_rank(search_vector,websearch_to_tsquery('simple',$2)) AS score
  FROM memories WHERE workspace_id=$1::text::uuid AND NOT deleted
    AND kind='memory' AND $2<>'' AND search_vector @@ websearch_to_tsquery('simple',$2)
  ORDER BY score DESC,updated_at DESC,id LIMIT 51)
 UNION ALL
 (SELECT kind,id,workspace_id,title,content,source,revision,updated_at,0
  FROM memories WHERE workspace_id=$1::text::uuid AND NOT deleted AND kind<>'memory'
  ORDER BY kind,title,id LIMIT 101)
)
SELECT kind,id::text,workspace_id::text,title,content,source,revision
FROM selected
-- Preserve the original presentation order within the 51 candidates.
ORDER BY score DESC, kind, title, selected.id
