-- Index de co-occurrence : le listing d'un tag part de `file_tag` sans scanner `file`.
CREATE INDEX file_tag_tag_file_idx ON file_tag(tag_id, file_id);

-- Statistiques des nouveaux plans : co-occurrence, compteurs et listings par tag.
ANALYZE;
