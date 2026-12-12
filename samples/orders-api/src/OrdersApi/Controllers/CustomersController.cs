using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;
using OrdersApi.Abstractions;
using OrdersApi.Contracts;
using OrdersApi.Domain;

namespace OrdersApi.Controllers;

[ApiController]
[Authorize]
[Route("api/customers")]
public class CustomersController(
    ICustomerRepository customers,
    ILogger<CustomersController> logger) : ControllerBase
{
    [HttpGet]
    public async Task<IReadOnlyList<Customer>> List()
    {
        return await customers.ListAsync(User.TenantId());
    }

    [HttpGet("{customerId:guid}")]
    public async Task<ActionResult<Customer>> Get(Guid customerId)
    {
        var customer = await customers.FindAsync(User.TenantId(), customerId);
        if (customer is null)
        {
            logger.LogCritical("Customer {CustomerId} was not found", customerId);
            return NotFound();
        }
        return customer;
    }

    [HttpPost]
    public async Task<IActionResult> Create(CreateCustomerRequest request)
    {
        var customer = new Customer { TenantId = User.TenantId(), Name = request.Name, Email = request.Email };
        await customers.AddAsync(customer);
        logger.LogInformation("Created customer {Name} <{Email}>", customer.Name, customer.Email);
        return Created($"api/customers/{customer.Id}", new { customer.Id });
    }

    [Authorize(Roles = "Support,Admin,Sales")]
    [HttpDelete("{customerId:guid}")]
    public async Task<IActionResult> Delete(Guid customerId)
    {
        var customer = await customers.FindAsync(User.TenantId(), customerId);
        if (customer is null)
        {
            return NotFound();
        }
        await customers.RemoveAsync(customer);
        return NoContent();
    }
}
