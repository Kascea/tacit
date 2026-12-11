using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;

namespace OrdersApi.Controllers;

[ApiController]
[Authorize(Roles = "Admin")]
[Route("api/imports")]
public class ImportsController(IConfiguration configuration) : ControllerBase
{
    private readonly string folder = configuration["Imports:Folder"] ?? "imports";

    [HttpGet("{fileName}")]
    public IActionResult Download(string fileName)
    {
        var path = Path.GetFullPath(Path.Combine(folder, fileName));
        return PhysicalFile(path, "text/csv");
    }

    [HttpDelete("{fileName}")]
    public IActionResult Delete(string fileName)
    {
        if (fileName != Path.GetFileName(fileName) || Path.GetExtension(fileName) != ".csv")
        {
            return Problem("Use the plain name of a .csv file.", statusCode: 400);
        }
        var path = Path.GetFullPath(Path.Combine(folder, fileName));
        if (!System.IO.File.Exists(path))
        {
            return NotFound();
        }
        System.IO.File.Delete(path);
        return NoContent();
    }
}
