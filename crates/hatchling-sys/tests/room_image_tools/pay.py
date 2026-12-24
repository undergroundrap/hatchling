def pay(owed, paid):
    if owed > paid:
        return owed - paid
    return 0
