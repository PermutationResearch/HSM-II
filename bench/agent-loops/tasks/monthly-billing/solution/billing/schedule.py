from calendar import monthrange
from datetime import date


def add_months(day, months):
    index = day.month - 1 + months
    year, month = day.year + index // 12, index % 12 + 1
    return date(year, month, min(day.day, monthrange(year, month)[1]))


def charge_dates(signup, count, months=1):
    return [add_months(signup, months * n) for n in range(1, count + 1)]


def next_charge(signup, today, months=1):
    n = 1
    while add_months(signup, months * n) <= today:
        n += 1
    return add_months(signup, months * n)
