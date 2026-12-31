"""Write the table of MAVLink messages the edge filter can check, from MAVLink's own C library.

Not part of any crate and not run by CI: run it by hand to take a newer MAVLink, then review the
diff. ci/mavlink/filter_check.py checks the table against pymavlink on every run of the `tak` job.

    curl -sfL https://raw.githubusercontent.com/mavlink/c_library_v2/<commit>/all/all.h |
        python3 ci/mavlink/messages.py <commit> > adapters/src/mavlink_messages.rs
"""

import re
import sys


def main(commit):
    # {msgid, crc_extra, min_msg_len, max_msg_len, flags, target_system_ofs, target_component_ofs}
    entry = re.compile(r"\{(\d+), (\d+), (\d+), \d+, \d+, \d+, \d+\}")
    line = next(l for l in sys.stdin if l.startswith("#define MAVLINK_MESSAGE_CRCS "))
    rows = sorted(tuple(map(int, e)) for e in entry.findall(line))
    if len(rows) != line.count("{") - 1:
        sys.exit("an entry of MAVLINK_MESSAGE_CRCS did not read")
    print("//! Written by ci/mavlink/messages.py from `all/all.h` in github.com/mavlink/c_library_v2 at")
    print(f"//! {commit}. Source and licence: adapters/mavlink/README.md.")
    print()
    print("/// Every message of every dialect in MAVLink's `all` set, by ID: (message ID, CRC_EXTRA, payload")
    print("/// length without extension fields).")
    print("pub const MESSAGES: &[(u32, u8, u8)] = &[")
    for row in rows:
        print(f"    {row},")
    print("];")


if __name__ == "__main__":
    main(sys.argv[1])
