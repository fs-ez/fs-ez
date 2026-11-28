-- Table dérivée des fichiers racine : complément exact de `virtual_folder_file`.
CREATE TABLE root_file (
  file_id INTEGER PRIMARY KEY REFERENCES file(id) ON DELETE CASCADE
);

INSERT INTO root_file(file_id)
SELECT f.id FROM file f
WHERE NOT EXISTS (
  SELECT 1 FROM virtual_folder_file vf WHERE vf.file_id = f.id
);
