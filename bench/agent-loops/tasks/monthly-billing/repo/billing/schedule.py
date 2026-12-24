from datetime import date


def add_months(day, months):
    index = day.month - 1 + months
    year, month = day.year + index // 12, index % 12 + 1
    if months % 12 == 0:
        return day.replace(year=year)
    last = {2: 28, 4: 30, 6: 30, 9: 30, 11: 30}.get(month, 31)
    return date(year, month, min(day.day, last))


def charge_dates(signup, count, months=1):
    dates, day = [], signup
    for _ in range(count):
        day = add_months(day, months)
        dates.append(day)
    return dates


def next_charge(signup, today, months=1):
    day = signup
    while day <= today:
        day = add_months(day, months)
    return day
