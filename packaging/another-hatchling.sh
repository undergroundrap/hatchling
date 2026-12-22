# Sourced by install.sh: whether another Hatchling runs on this machine
# (#1099).
#
# Every WSL2 distro on a PC shares one tree of control groups. So the
# service of a Hatchling in one distro, and of one in another, have the same
# group: the second starts without what its cells need, or not at all, and
# the first can lose its own. The installer asks before it makes anything.

# Stops the install when the service's group holds a process of another
# distro's. The kernel shows this distro one as 0, since it has no number
# here. This distro's own Hatchling has numbers, so an update goes on, and
# so does an install over the empty group that a stopped distro leaves.
refuse_another_hatchling() {
  find /sys/fs/cgroup/system.slice/hatchling.service -name cgroup.procs -exec cat {} + 2> /dev/null \
    | grep -qx 0 || return 0
  fail "another Hatchling is running on this machine, most likely in another WSL distro, and two can't run at once: nothing was installed. Stop that one first, then run this again, or use that one"
}
