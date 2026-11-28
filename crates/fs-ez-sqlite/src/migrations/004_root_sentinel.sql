-- Dossier sentinelle de la racine, invisible et jamais supprimé.
INSERT OR IGNORE INTO virtual_folder(id, parent_id, name, position, created_at, updated_at)
VALUES (0, NULL, '', 0, '2026-01-01T00:00:00.000000000Z', '2026-01-01T00:00:00.000000000Z');

-- Chaque fichier doit avoir un membership, y compris les fichiers racine.
INSERT OR IGNORE INTO virtual_folder_file(file_id, folder_id)
SELECT f.id, 0 FROM file f
WHERE NOT EXISTS (SELECT 1 FROM virtual_folder_file vf WHERE vf.file_id = f.id);

DROP TABLE root_file;
