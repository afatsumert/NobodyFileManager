import ftplib
import os
import json
import posixpath
import re
import ssl
import sys
import uuid


messages = {}


def message_text(key, **values):
    return messages.get(key, key).format(**values)


class ResumedFTP_TLS(ftplib.FTP_TLS):
    # Veri bağlantılarında kontrol kanalındaki TLS oturumunu yeniden kullanır.
    def ntransfercmd(self, cmd, rest=None):
        conn, size = ftplib.FTP.ntransfercmd(self, cmd, rest)
        if self._prot_p:
            conn = self.context.wrap_socket(
                conn,
                server_hostname=self.host,
                session=getattr(self.sock, "session", None),
            )
        return conn, size


def connect(profile):
    if profile["tls"]:
        context = ssl.create_default_context()
        if profile.get("allow_invalid_cert"):
            context.check_hostname = False
            context.verify_mode = ssl.CERT_NONE
        ftp = ResumedFTP_TLS(context=context, timeout=12)
    else:
        ftp = ftplib.FTP(timeout=12)
    try:
        ftp.connect(profile["host"], profile["port"])
        ftp.login(profile["user"] or "anonymous", profile["password"])
        if profile["tls"]:
            ftp.prot_p()
        return ftp
    except BaseException:
        ftp.close()
        raise


UNIX = re.compile(r"^([d\-lcbsp])\S*\s+\d+\s+\S+\s+\S+\s+(\d+)\s+\S+\s+\S+\s+\S+\s+(.*)$")
DOS = re.compile(r"^\d{2}-\d{2}-\d{2,4}\s+\d{1,2}:\d{2}(?:AM|PM)\s+(<DIR>|\d+)\s+(.*)$", re.I)


def entry(name, directory, size, modified=None):
    if name not in {"", ".", ".."} and not any(c in name for c in "/\r\n\0"):
        return {"name": name, "directory": directory, "size": size, "modified": modified}


def _parse_list_lines(ftp, command):
    result = []
    unrecognized = False

    def read(line):
        nonlocal unrecognized
        if match := UNIX.fullmatch(line):
            kind, size, name = match.groups()
            item = entry(name.split(" -> ", 1)[0] if kind == "l" else name, kind == "d", int(size))
        elif match := DOS.fullmatch(line):
            size, name = match.groups()
            item = entry(name, not size.isdecimal(), int(size) if size.isdecimal() else None)
        else:
            unrecognized |= bool(line.strip()) and not line.startswith("total ")
            return
        if item is not None:
            result.append(item)

    ftp.retrlines(command, read)
    if unrecognized and not result:
        raise ValueError(message_text("python_ftp_listing_format"))
    return result


def entries(ftp, show_all=False):
    try:
        result = []
        for name, facts in ftp.mlsd(facts=["type", "size", "modify"]):
            kind = facts.get("type", "").lower()
            if kind in {"cdir", "pdir"}:
                continue
            size = facts.get("size", "")
            modify = facts.get("modify") or None
            item = entry(name, kind == "dir", int(size) if size.isdecimal() else None, modify)
            if item is not None:
                result.append(item)
        return result
    except ftplib.error_perm as err:
        if str(err)[:3] not in {"500", "501", "502", "504", "550"}:
            raise
    # Silme sırasında gizli nokta dosyalarını da görebilmek için önce LIST -a denenir.
    if show_all:
        try:
            return _parse_list_lines(ftp, "LIST -a")
        except ftplib.error_perm:
            pass
    return _parse_list_lines(ftp, "LIST")


def current_listing(ftp):
    return {"path": ftp.pwd(), "entries": entries(ftp)}


def destination_entry(ftp, name, listing):
    match = next((item for item in listing if item["name"] == name), None)
    if match is not None:
        if not match["directory"] and match["size"] is None:
            try:
                ftp.voidcmd("TYPE I")
                match["size"] = ftp.size(match["name"])
            except ftplib.error_perm:
                pass
        return match
    # LIST may omit hidden files. Probe this particular name before publishing it.
    try:
        details = ftp.sendcmd("MLST " + name)
        kind = re.search(r"(?:^|\s|;)type=([^;]+);", details, re.I)
        size = re.search(r"(?:^|\s|;)size=(\d+);", details, re.I)
        if kind:
            return entry(name, kind[1].lower() == "dir", int(size[1]) if size else None)
    except ftplib.error_perm:
        pass
    ftp.voidcmd("TYPE I")
    try:
        size = ftp.size(name)
        return entry(name, False, size) if size is not None else None
    except ftplib.error_perm:
        return None


class TransferCancelled(Exception):
    pass


def choose_conflict(name, local_size, existing, different_kind):
    print(json.dumps({"conflict": {"name": name, "source_size": local_size,
          "target_size": existing["size"], "different_kind": different_kind}}, ensure_ascii=True), flush=True)
    line = sys.stdin.readline()
    answer = json.loads(line).get("choice") if line else "cancel"
    if answer == "replace" and not different_kind:
        return "replace"
    if answer == "keep":
        return "keep"
    raise TransferCancelled()


def free_name(ftp, name, listing, directory):
    stem, extension = (name, "") if directory else posixpath.splitext(name)
    for number in range(1, 10000):
        candidate = f"{stem} ({number}){extension}"
        if destination_entry(ftp, candidate, listing) is None:
            return candidate
    raise ValueError(message_text("python_ftp_copy_name"))


def publish(ftp, temporary, name, replace):
    try:
        ftp.rename(temporary, name)
    except ftplib.error_perm:
        if not replace:
            raise
        # Some FTP servers refuse to rename over a file. Preserve it until the new file is in place.
        backup = f".nfm-backup-{uuid.uuid4().hex}.part"
        ftp.rename(name, backup)
        try:
            ftp.rename(temporary, name)
        except ftplib.all_errors as error:
            try:
                ftp.rename(backup, name)
            except ftplib.all_errors as rollback_error:
                raise ValueError(message_text("python_ftp_backup_rollback", backup=backup, rollback_error=rollback_error)) from error
            raise
        try:
            ftp.delete(backup)
        except ftplib.all_errors as error:
            raise ValueError(message_text("python_ftp_backup_uploaded", backup=backup, error=error)) from error


def upload(ftp, request):
    copied = 0
    created = 0

    def send_item(local, remote_parent, name):
        nonlocal copied, created
        if entry(name, False, None) is None:
            raise ValueError(message_text("python_ftp_invalid_name"))
        metadata = os.lstat(local)
        if os.path.islink(local) or getattr(metadata, "st_file_attributes", 0) & 0x400:
            raise ValueError(message_text("python_ftp_redirected_item", name=name))
        directory = os.path.isdir(local)
        if not directory and not os.path.isfile(local):
            raise ValueError(message_text("python_ftp_item_not_transferable", name=name))
        ftp.cwd(remote_parent)
        listing = entries(ftp)
        existing = destination_entry(ftp, name, listing)
        replace = False
        if existing is not None:
            if directory and existing["directory"]:
                name = existing["name"]
            else:
                answer = choose_conflict(name, None if directory else metadata.st_size,
                                         existing, directory != existing["directory"])
                if answer == "keep":
                    name = free_name(ftp, name, listing, directory)
                else:
                    name = existing["name"]
                    replace = True
                existing = None if answer == "keep" else existing

        if directory:
            if existing is None:
                ftp.mkd(name)
                created += 1
            child_parent = posixpath.join(remote_parent, name)
            with os.scandir(local) as children:
                for child in children:
                    send_item(child.path, child_parent, child.name)
            return

        temporary = f".nfm-upload-{uuid.uuid4().hex}.part"
        published = False
        try:
            with open(local, "rb") as source:
                ftp.storbinary("STOR " + temporary, source)
            # Re-check a free name after streaming in case another client created it meanwhile.
            latest = destination_entry(ftp, name, entries(ftp))
            if not replace and latest is not None:
                raise ValueError(message_text("python_ftp_target_appeared", name=name))
            publish(ftp, temporary, name, replace)
            published = True
            copied += 1
        finally:
            if not published:
                try:
                    ftp.delete(temporary)
                except ftplib.all_errors:
                    pass

    notice = None
    try:
        for item in request["files"]:
            send_item(item["local"], request["directory"], item["name"])
    except TransferCancelled:
        notice = message_text("python_ftp_transfer_canceled", copied=copied, created=created)
    except ftplib.all_errors + (ValueError,) as error:
        if not copied and not created:
            raise
        raise ValueError(message_text("python_ftp_transfer_stopped", copied=copied, created=created, error=error)) from error
    ftp.cwd(request["view"])
    listing = current_listing(ftp)
    listing["notice"] = notice
    return listing


def delete_directory(ftp, target):
    if not target or target.strip() in {"", "/", "."}:
        raise ValueError(message_text("python_ftp_invalid_name"))
    origin = ftp.pwd()

    # Sunucu dolu klasörde RMD'yi reddedebileceği için içeriği özyinelemeli olarak temizler.
    def remove_dir_cmd(real_path):
        try:
            ftp.rmd(real_path)
            return
        except ftplib.error_perm:
            base = posixpath.basename(real_path.rstrip("/"))
            if base and base != real_path:
                ftp.rmd(base)
                return
            raise

    def remove_tree(path, visited):
        try:
            ftp.rmd(path)
            return
        except ftplib.error_perm:
            pass

        ftp.cwd(path)
        real = ftp.pwd()
        if real in {"", "/"} or real in visited or len(visited) >= 128:
            raise ValueError(message_text("python_ftp_invalid_name"))
        next_visited = visited | {real}

        for item in entries(ftp, show_all=True):
            child_name = item["name"]
            if item["directory"]:
                try:
                    remove_tree(posixpath.join(real, child_name), next_visited)
                except ftplib.error_perm:
                    # Bazı sunucularda dizin gibi görünen sembolik bağlar dosya gibi silinebilir.
                    ftp.cwd(real)
                    ftp.delete(child_name)
            else:
                ftp.delete(child_name)

        parent = posixpath.dirname(real.rstrip("/")) or "/"
        ftp.cwd(parent)
        try:
            remove_dir_cmd(real)
        except ftplib.error_perm:
            # LIST -a göstermeyen sunucular için kalan gizli dosyaları NLST -a ile temizlemeyi dener.
            ftp.cwd(real)
            try:
                extras = ftp.nlst("-a")
            except ftplib.all_errors:
                extras = []
            for raw_name in extras:
                base = posixpath.basename(raw_name.rstrip("/"))
                if base in {"", ".", ".."}:
                    continue
                try:
                    ftp.delete(base)
                except ftplib.all_errors:
                    remove_tree(posixpath.join(real, base), next_visited)
                    ftp.cwd(real)
            ftp.cwd(parent)
            remove_dir_cmd(real)

    try:
        remove_tree(target, set())
    finally:
        try:
            ftp.cwd(origin)
        except ftplib.all_errors:
            pass


def main():
    global messages
    profile = json.loads(sys.stdin.readline())
    ftp = None
    for line in sys.stdin:
        request = json.loads(line)
        messages = request.get("messages", {})
        try:
            if ftp is None:
                ftp = connect(profile)
            op = request["op"]
            if op == "list":
                path = request["path"]
                if path:
                    ftp.cwd(path)
                response = current_listing(ftp)
            elif op == "download":
                with open(request["destination"], "wb") as target:
                    ftp.retrbinary("RETR " + request["path"], target.write)
                response = {}
            elif op == "upload":
                response = upload(ftp, request)
            elif op == "mkdir":
                ftp.mkd(request["path"])
                response = current_listing(ftp)
            elif op == "rename":
                ftp.rename(request["from"], request["to"])
                response = current_listing(ftp)
            elif op == "delete":
                if request.get("directory"):
                    delete_directory(ftp, request["path"])
                else:
                    ftp.delete(request["path"])
                response = current_listing(ftp)
            else:
                raise ValueError(message_text("python_ftp_unknown_operation"))
        except ftplib.all_errors + (ValueError,) as error:
            if isinstance(error, ssl.SSLCertVerificationError):
                detail = error.verify_message or str(error)
                message = (
                    message_text("python_ftp_certificate_error", detail=detail)
                    + message_text("python_ftp_certificate_option")
                )
            else:
                message = str(error) or message_text("python_ftp_connection_closed")
            response = {"error": message}
            if isinstance(error, (OSError, EOFError, ftplib.error_proto)) or str(error).startswith("421"):
                if ftp is not None:
                    ftp.close()
                ftp = None
        print(json.dumps(response, ensure_ascii=True), flush=True)
    if ftp is not None:
        ftp.close()


if __name__ == "__main__":
    main()
