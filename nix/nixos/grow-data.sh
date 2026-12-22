# Grows the data partition of the box (LUMONDATA, ext4, the last partition of the stick) up to LUMON_DATA_MIB, when the stick
# has room after it: the image has a 256 MiB partition, and the stick it is written to is many times larger. Safe to run at
# every start: it does nothing when the partition has its size already, or is not what it expects.
#   LUMON_DATA_MIB    size to grow to, in MiB (default 8192); 0 does nothing
#   LUMON_DATA_MOUNT  where the data partition is mounted (default /var/lib/lumon)
set -euo pipefail

target_mib=${LUMON_DATA_MIB:-8192}
mount_point=${LUMON_DATA_MOUNT:-/var/lib/lumon}

say() { echo "lumon-grow-data: $*"; }

[ "$target_mib" -gt 0 ] || { say "disabled"; exit 0; }
part=$(findmnt -n -o SOURCE --target "$mount_point")
[ -b "$part" ] || { say "$mount_point is not on a block device ($part)"; exit 0; }
[ "$(findmnt -n -o FSTYPE --target "$mount_point")" = ext4 ] || { say "not ext4, left alone"; exit 0; }
name=$(basename "$part")
[ -e "/sys/class/block/$name/partition" ] || { say "$part is not a partition"; exit 0; }
disk="/dev/$(lsblk -no PKNAME "$part")"
number=$(cat "/sys/class/block/$name/partition")
# only a plain MBR table: the grow rewrites one entry of it, a GPT would also need its backup header moved
[ "$(blkid -p -o value -s PTTYPE "$disk")" = dos ] || { say "$disk has no MBR partition table, left alone"; exit 0; }

start=$(cat "/sys/class/block/$name/start")
size=$(cat "/sys/class/block/$name/size")
disk_size=$(blockdev --getsz "$disk")

# it has to be the last partition: nothing may start after it
for other in /sys/class/block/"$(basename "$disk")"/"$(basename "$disk")"*; do
  [ -e "$other/start" ] || continue
  if [ "$(cat "$other/start")" -gt "$start" ]; then say "$(basename "$other") follows $name, left alone"; exit 0; fi
done

# whole MiB, from where the partition starts to the end of the stick, at most the target
room=$(( (disk_size - start) / 2048 * 2048 ))
want=$(( target_mib * 2048 ))
[ "$want" -le "$room" ] || want=$room
if [ "$want" -le $(( size + 2048 )) ]; then
  say "$name is $((size / 2048)) MiB; nothing to grow (room for $((room / 2048)) MiB)"
else
  say "growing $name from $((size / 2048)) MiB to $((want / 2048)) MiB"
  # the same change twice: first without writing anything, so that a refusal leaves the table as it is
  echo ", ${want}" | sfdisk --no-reread --no-act -N "$number" "$disk" >/dev/null
  echo ", ${want}" | sfdisk --no-reread -N "$number" "$disk" >/dev/null
  # the kernel takes the new size of a partition that is in use
  partx --update --nr "$number" "$disk"
fi
# also when an earlier start grew the partition and was cut short: the file system fills the partition (no-op when it does)
resize2fs "$part"
