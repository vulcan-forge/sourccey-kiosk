export function compactAddress(ip?: string) {
  const addresses = ip?.trim().split(/\s+/);
  return (
    addresses?.find((value) => /^\d+(\.\d+){3}$/.test(value)) ||
    (addresses?.some((value) => value.includes(":")) ? "IPv6 only" : "")
  );
}
