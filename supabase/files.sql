-- Giggles Pet: files in team chat (PDFs, documents, photos, pasted screenshots), up to 10 MB.
-- Run once in your Supabase project: Dashboard -> SQL Editor -> New query -> paste -> Run.
-- Safe to run again. Undo with files-rollback.sql.
--
-- Same security model as setup.sql:
--   * Files are encrypted on the sender's PC with the team's chat key (AES-256-GCM) before
--     upload, so this table only ever holds unreadable bytes.
--   * The table is not exposed; pets use the two functions below, with a valid TEAM CODE.
--   * Files are deleted 12 hours after upload, freeing the space.

create table if not exists public.pet_files (
  team_id     uuid not null references public.pet_teams(id) on delete cascade,
  file_id     uuid not null,
  part        integer not null,             -- the encrypted file is sent in pieces of ~512 KB
  data        text not null,                -- base64
  created_at  timestamptz not null default now(),
  primary key (team_id, file_id, part)
);
create index if not exists pet_files_age on public.pet_files (created_at);
alter table public.pet_files enable row level security;
revoke all on public.pet_files from anon, authenticated;

-- Upload one piece of a file. Also clears out files older than 12 hours.
create or replace function public.pet_file_put(p_code text, p_file uuid, p_part integer, p_data text)
returns void
language plpgsql security definer
set search_path = public
as $$
declare
  t uuid := public.pet_team_id(p_code);
begin
  if t is null then
    raise exception 'invalid team code' using errcode = '28000';
  end if;
  -- 10 MB file -> ~14 MB of base64, at most 28 pieces of 512 KB (plus a little slack)
  if p_part < 0 or p_part >= 32 or octet_length(coalesce(p_data, '')) > 720000 then
    raise exception 'file too big';
  end if;
  delete from public.pet_files where created_at < now() - interval '12 hours';
  insert into public.pet_files (team_id, file_id, part, data)
  values (t, p_file, p_part, p_data)
  on conflict (team_id, file_id, part) do update set data = excluded.data, created_at = now();
end;
$$;

-- Download one piece. Nothing comes back once the file is older than 12 hours.
create or replace function public.pet_file_get(p_code text, p_file uuid, p_part integer)
returns text
language plpgsql stable security definer
set search_path = public
as $$
declare
  t uuid := public.pet_team_id(p_code);
begin
  if t is null then
    raise exception 'invalid team code' using errcode = '28000';
  end if;
  return (select f.data from public.pet_files f
          where f.team_id = t and f.file_id = p_file and f.part = p_part
            and f.created_at > now() - interval '12 hours');
end;
$$;

revoke execute on function public.pet_file_put(text, uuid, integer, text) from public;
revoke execute on function public.pet_file_get(text, uuid, integer) from public;
grant execute on function public.pet_file_put(text, uuid, integer, text) to anon, authenticated;
grant execute on function public.pet_file_get(text, uuid, integer) to anon, authenticated;
