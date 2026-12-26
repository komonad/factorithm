"""CP-SAT backend for the same finite domains consumed by the native solver."""

from ortools.sat.python import cp_model

from worker import serve


def solve(data, budget=0.15):
    model = cp_model.CpModel()
    blocked = data["blocked"]
    variables = []
    terms = []
    for i, choices in enumerate(data["unary"]):
        valid = [(index, cost) for index, cost in enumerate(choices) if cost != blocked]
        if not valid:
            return [], 0
        x = model.new_int_var(0, len(choices) - 1, f"x{i}")
        cost = model.new_int_var(min(p for _, p in valid), max(p for _, p in valid), "")
        model.add_allowed_assignments([x, cost], valid)
        variables.append(x)
        terms.append(cost)
    for i, j, values in data["pairs"]:
        width = len(data["unary"][j])
        allowed = [(*divmod(k, width), p) for k, p in enumerate(values) if p != blocked]
        if not allowed:
            return [], 0
        lo = min(p for _, _, p in allowed)
        hi = max(p for _, _, p in allowed)
        if lo == hi:
            model.add_allowed_assignments(
                [variables[i], variables[j]], [(a, b) for a, b, _ in allowed]
            )
        else:
            price = model.new_int_var(lo, hi, "")
            model.add_allowed_assignments([variables[i], variables[j], price], allowed)
            terms.append(price)
    if data["hints"]:
        for x, v in zip(variables, data["hints"][0]):
            model.add_hint(x, v)
    model.minimize(sum(terms))
    engine = cp_model.CpSolver()
    engine.parameters.random_seed = data["seed"] & 0x7FFFFFFF
    engine.parameters.num_search_workers = 1
    engine.parameters.max_deterministic_time = budget
    status = engine.solve(model)
    if status == cp_model.MODEL_INVALID:
        raise ValueError(engine.response_stats())
    if status == cp_model.OPTIMAL or status == cp_model.FEASIBLE:
        return [[engine.value(x) for x in variables]], 1
    return [], 0


if __name__ == "__main__":
    serve("CP-SAT", solve)
