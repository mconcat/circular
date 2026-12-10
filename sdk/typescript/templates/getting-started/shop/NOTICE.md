# Astronomy Shop

This shop adapts the OpenTelemetry Authors’ Astronomy Shop at commit
`fc7f2a68dcf925178773243aefe9904ab711c178`. The accompanying LICENSE contains
the upstream Apache License, Version 2.0. [OpenTelemetry demo source](https://github.com/open-telemetry/opentelemetry-demo/tree/fc7f2a68dcf925178773243aefe9904ab711c178)

The ten products come from `src/postgresql/init.sql`, lines 85–94. Each listing
keeps its ID, name, description, price, and categories. The Comet Book retains
the image credit in its description. The shop omits the image files and the
picture field.

The HTTP routes and JSON fields follow the products, recommendations, cart,
and checkout handlers in `src/frontend/pages/api/`, their gateways in
`src/frontend/gateways/`, and the types in `src/frontend/protos/demo.ts` and
`src/frontend/types/Cart.ts`. Two JavaScript files take the place of the demo’s
services. The catalog stays in memory, recommendations follow catalog order,
and orders use USD. Each order reports its item total in the extra `total`
field. The local shop charges no payment and arranges no shipping.

Order arithmetic comes from `src/checkout/money/money.go`. The local sum
accumulates whole units and fractional units as integer nanos, then splits the
result into units and nanos. This corrects the upstream carry when the inputs
have zero whole units.

Three scenarios come from `src/flagd/demo.flagd.json`. The tutorial keeps
their behavior in the shop code so an edit takes effect on the next request.

- **Catalog contention.** In `src/product-catalog/main.go`, the demo checks
  every ten seconds and takes an exclusive table lock for thirty seconds.
  Single-product reads wait on that table too. Here each list request holds
  the lock for about one second. Single-product reads use a separate lookup.
- **Unavailable product.** The same Go file can reject a single product
  selected by flagd. Here the catalog keeps a list of unavailable product IDs.
- **Cart left full.** In `src/cart/src/services/CartService.cs`, the flag can
  send an empty-cart request to a failing store. In `src/checkout/main.go`,
  checkout discards the result. Here checkout uses the order ID as the cart
  key and discards the result of the deletion.
