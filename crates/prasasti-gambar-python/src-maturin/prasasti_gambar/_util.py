"""Internal helpers shared by the facades."""

from __future__ import annotations

from dataclasses import fields, is_dataclass
from typing import TYPE_CHECKING, TypeVar

if TYPE_CHECKING:
    from typing import Any

__all__ = ["native", "resolve"]

T = TypeVar("T")


def native(value: Any) -> Any:
    """Converts dataclasses to plain dicts without copying buffers.

    dataclasses.asdict deep-copies every value, which would duplicate byte
    buffers and ICC profiles. Only dataclasses are unpacked here;
    everything else (bytes, numpy arrays, tuples) is passed through.
    """
    if is_dataclass(value) and not isinstance(value, type):
        return {field.name: native(getattr(value, field.name)) for field in fields(value)}
    if isinstance(value, list):
        return [native(item) for item in value]
    if isinstance(value, tuple):
        return tuple(native(item) for item in value)
    return value


def resolve(
    options: T | None,
    overrides: dict[str, Any],
    factory: type[T],
    label: str,
) -> T:
    """Builds an options object from either a prebuilt instance or keywords."""
    if options is not None and overrides:
        raise TypeError(f"pass either {label} or keyword options, not both")
    if options is not None:
        if not isinstance(options, factory):
            raise TypeError(f"{label} must be a {factory.__name__} instance")
        return options
    return factory(**overrides)
