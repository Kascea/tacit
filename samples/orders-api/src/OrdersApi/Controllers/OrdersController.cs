using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;
using OrdersApi.Abstractions;
using OrdersApi.Contracts;
using OrdersApi.Domain;
using OrdersApi.Services;

namespace OrdersApi.Controllers;

[ApiController]
[Authorize]
[Route("api/orders")]
public class OrdersController(
    OrderService service,
    IOrderRepository orders,
    ICustomerRepository customers,
    ILogger<OrdersController> logger) : ControllerBase
{
    private const int MaxPageSize = 100;

    [HttpGet]
    public async Task<ActionResult<List<OrderSummary>>> List(int page = 1, int pageSize = 20)
    {
        if (page < 1 || pageSize is < 1 or > MaxPageSize)
        {
            return Problem($"Use a page of at least 1 and a page size from 1 to {MaxPageSize}.", statusCode: 400);
        }
        return await service.GetSummariesAsync(User.TenantId(), (page - 1) * pageSize, pageSize);
    }

    [HttpPost]
    public async Task<IActionResult> Place(PlaceOrderRequest request)
    {
        var order = await service.PlaceAsync(User.TenantId(), request);
        logger.LogInformation("Placed order {OrderId}", order.Id);
        return Created($"api/orders/{order.Id}", new { order.Id });
    }

    [HttpGet("{orderId:guid}/quote")]
    public async Task<ActionResult<Quote>> GetQuote(Guid orderId)
    {
        var order = await orders.FindAsync(orderId);
        if (order is null)
        {
            return NotFound();
        }
        var customer = await customers.FindAsync(User.TenantId(), order.CustomerId);
        var discount = 0m;
        if (customer?.Tier == CustomerTier.Gold)
        {
            discount = order.Subtotal * 0.10m;
        }
        else if (customer?.Tier == CustomerTier.Silver && order.Lines.Count > 3)
        {
            discount = order.Subtotal * 0.05m;
        }
        if (order.Subtotal - discount < 20m)
        {
            discount = 0;
        }
        return new Quote(order.Subtotal, discount, order.Subtotal - discount);
    }
}
