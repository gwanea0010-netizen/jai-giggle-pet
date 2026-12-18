-- Undo files.sql: removes the chat-file functions and table (and any files still stored).
-- Nothing else in the Giggles Pet setup is touched.
drop function if exists public.pet_file_get(text, uuid, integer);
drop function if exists public.pet_file_put(text, uuid, integer, text);
drop table if exists public.pet_files;
